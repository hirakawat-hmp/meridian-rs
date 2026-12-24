//! Marketing mix modeling with the `meridian` engine, for Claude: an MCP server on stdio.
//! `worker <run_id>` is the process that fits a model, `dashboard` the one that serves pages.
//! `serve` has the MCP server and the pages over HTTP.

mod dashboard;
mod dataset;
mod error;
mod fit;
mod pages;
mod pptx;
mod process;
mod report;
mod slide;
mod store;
mod tools;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => tools::serve().map_err(|e| e.to_string()),
        ["worker", run_id] => fit::work(run_id).map_err(|e| e.to_string()),
        ["dashboard"] => dashboard::run().map_err(|e| e.to_string()),
        ["serve"] => dashboard::serve_all("127.0.0.1:47800").map_err(|e| e.to_string()),
        ["serve", address] => dashboard::serve_all(address).map_err(|e| e.to_string()),
        _ => Err("usage: meridian-mcp [serve [<ip>:<port>] | worker <run_id> | dashboard]".to_string()),
    };
    // Standard output is for MCP messages alone.
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
