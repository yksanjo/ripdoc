use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use ripdoc_core::{chunk_document, extract_path, ingest_paths, BlockKind, ChunkOptions};

#[derive(Parser)]
#[command(
    name = "ripdoc",
    version,
    about = "Fast document extraction and chunking for RAG pipelines"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Extract and chunk files or directories, writing one JSON chunk per line.
    Ingest {
        /// Files or directories (searched recursively for pdf, docx, html, md, txt).
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output file (defaults to stdout).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Maximum approximate tokens per chunk.
        #[arg(long, default_value_t = 512)]
        max_tokens: usize,
        /// Tokens of overlap when a section spills into a new chunk.
        #[arg(long, default_value_t = 64)]
        overlap: usize,
        /// Prefix each chunk with its heading breadcrumb.
        #[arg(long)]
        include_headings: bool,
        /// Number of worker threads (defaults to all cores).
        #[arg(short = 'j', long)]
        threads: Option<usize>,
        /// Don't print the summary to stderr.
        #[arg(short, long)]
        quiet: bool,
    },
    /// Extract a single file and print its structure.
    Extract {
        file: PathBuf,
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Markdown)]
        format: OutputFormat,
    },
    /// Show how a single file would be chunked.
    Chunk {
        file: PathBuf,
        #[arg(long, default_value_t = 512)]
        max_tokens: usize,
        #[arg(long, default_value_t = 64)]
        overlap: usize,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    /// Structure rendered as Markdown.
    Markdown,
    /// Plain text.
    Text,
    /// Full document as JSON.
    Json,
}

fn main() -> Result<()> {
    reset_sigpipe();
    let cli = Cli::parse();
    match cli.command {
        Command::Ingest {
            inputs,
            output,
            max_tokens,
            overlap,
            include_headings,
            threads,
            quiet,
        } => {
            if let Some(n) = threads {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build_global()
                    .ok();
            }
            // Parser panics are caught and reported per file; keep the
            // default hook from spraying backtraces over the output.
            std::panic::set_hook(Box::new(|_| {}));
            let opts = ChunkOptions {
                max_tokens,
                overlap_tokens: overlap,
                include_headings,
            };
            ingest(&inputs, output, &opts, quiet)
        }
        Command::Extract { file, format } => extract(&file, format),
        Command::Chunk {
            file,
            max_tokens,
            overlap,
        } => {
            let doc =
                extract_path(&file).with_context(|| format!("extracting {}", file.display()))?;
            let opts = ChunkOptions {
                max_tokens,
                overlap_tokens: overlap,
                include_headings: false,
            };
            for chunk in chunk_document(&doc, &opts) {
                let pages = match (chunk.page_start, chunk.page_end) {
                    (Some(a), Some(b)) if a == b => format!(" · p.{a}"),
                    (Some(a), Some(b)) => format!(" · pp.{a}-{b}"),
                    _ => String::new(),
                };
                println!(
                    "── chunk {} · {} tokens{} · {}",
                    chunk.index,
                    chunk.n_tokens,
                    pages,
                    if chunk.heading_path.is_empty() {
                        "(no heading)".into()
                    } else {
                        chunk.heading_path.join(" > ")
                    }
                );
                println!("{}\n", chunk.text);
            }
            Ok(())
        }
    }
}

fn ingest(
    inputs: &[PathBuf],
    output: Option<PathBuf>,
    opts: &ChunkOptions,
    quiet: bool,
) -> Result<()> {
    let start = Instant::now();
    let results = ingest_paths(inputs, opts);
    let elapsed = start.elapsed();

    let mut out: Box<dyn Write> = match &output {
        Some(path) => Box::new(BufWriter::new(
            File::create(path).with_context(|| format!("creating {}", path.display()))?,
        )),
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };

    let (mut files, mut chunks, mut tokens, mut failed, mut empty) = (0, 0, 0, 0, 0);
    for result in &results {
        files += 1;
        match &result.outcome {
            Ok(cs) => {
                if cs.is_empty() {
                    empty += 1;
                    if !quiet {
                        eprintln!(
                            "warning: {}: no text found (scanned PDF? needs OCR)",
                            result.source
                        );
                    }
                }
                for c in cs {
                    serde_json::to_writer(&mut out, c)?;
                    out.write_all(b"\n")?;
                    chunks += 1;
                    tokens += c.n_tokens;
                }
            }
            Err(e) => {
                failed += 1;
                if !quiet {
                    eprintln!("error: {}: {e}", result.source);
                }
            }
        }
    }
    out.flush()?;

    if !quiet {
        let secs = elapsed.as_secs_f64().max(1e-9);
        eprintln!(
            "ripdoc: {files} files → {chunks} chunks (~{tokens} tokens) in {:.2}s · {:.0} files/s · {failed} failed · {empty} empty",
            secs,
            files as f64 / secs
        );
    }
    if files == 0 {
        anyhow::bail!("no supported files found");
    }
    Ok(())
}

fn extract(file: &PathBuf, format: OutputFormat) -> Result<()> {
    let doc = extract_path(file).with_context(|| format!("extracting {}", file.display()))?;
    match format {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&doc)?),
        OutputFormat::Text => println!("{}", doc.text()),
        OutputFormat::Markdown => {
            let mut page = None;
            for block in &doc.blocks {
                if block.page.is_some() && block.page != page {
                    page = block.page;
                    println!("<!-- page {} -->\n", page.unwrap_or_default());
                }
                match &block.kind {
                    BlockKind::Heading { level } => {
                        println!("{} {}\n", "#".repeat(*level as usize), block.text)
                    }
                    BlockKind::ListItem => println!("- {}\n", block.text),
                    BlockKind::Code => println!("```\n{}\n```\n", block.text),
                    BlockKind::Table => {
                        let mut rows = block.text.lines();
                        if let Some(header) = rows.next() {
                            let cols = header.split(" | ").count();
                            println!("| {header} |");
                            println!("|{}", " --- |".repeat(cols));
                            for row in rows {
                                println!("| {row} |");
                            }
                            println!();
                        }
                    }
                    BlockKind::Paragraph => println!("{}\n", block.text),
                }
            }
        }
    }
    Ok(())
}

/// Exit quietly when stdout is closed early (for example when piped into `head`) instead of
/// panicking with "broken pipe", like standard Unix tools.
fn reset_sigpipe() {
    #[cfg(unix)]
    // SAFETY: restoring the default SIGPIPE disposition at startup, before
    // any threads are spawned.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}
