//! `umbara-cli visual`: a Luau script turned into a visual script, and a visual script's
//! Luau (see `umbara_script::visual`).

use std::path::{Path, PathBuf};

use umbara_script::visual::{ScriptGraph, convert::convert};

use crate::args::Args;

const USAGE: &str = "visual convert <script.luau> [--out <file.uscriptgraph>] [--force]\n       visual luau <script.uscriptgraph>";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["force"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let (Some(what), Some(file)) = (args.positional.first(), args.positional.get(1)) else {
        eprintln!("usage: umbara-cli {USAGE}");
        return 2;
    };
    let result = match what.as_str() {
        "convert" => to_graph(Path::new(file), &args),
        "luau" => luau(Path::new(file)),
        _ => {
            eprintln!("usage: umbara-cli {USAGE}");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{file}: {e}");
            1
        }
    }
}

fn to_graph(path: &Path, args: &Args) -> Result<(), String> {
    let src = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let c = convert(&src)?;
    let out = args
        .get("out")
        .map(PathBuf::from)
        .unwrap_or_else(|| path.with_extension("uscriptgraph"));
    if out.exists() && !args.flag("force") {
        return Err(format!(
            "{} is there already (--force writes over it)",
            out.display()
        ));
    }
    let name = out
        .file_stem()
        .map_or_else(|| "Script".to_owned(), |s| s.to_string_lossy().into_owned());
    // What it makes has to compile, or the graph isn't written.
    let compiled = c.graph.compile(&name).map_err(|errors| {
        errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    umbara_script::compile(compiled.code.as_bytes(), &name)?;
    umbara_assets::write_atomic(&out, c.graph.to_ron()?).map_err(|e| e.to_string())?;
    println!(
        "{}: {} nodes, {} links, {} fields; {} kept as code",
        out.display(),
        c.graph.nodes.len(),
        c.graph.links.len(),
        c.graph.fields.len(),
        c.as_code
    );
    Ok(())
}

fn luau(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let g = ScriptGraph::from_ron(&text)?;
    let name = path
        .file_stem()
        .map_or_else(|| "Script".to_owned(), |s| s.to_string_lossy().into_owned());
    match g.compile(&name) {
        Ok(c) => {
            print!("{}", c.code);
            Ok(())
        }
        Err(errors) => Err(errors
            .iter()
            .map(|e| match g.node(e.node) {
                Some(n) => format!("node {} ({}): {}", n.id, n.title(), e.message),
                None => e.message.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n")),
    }
}
