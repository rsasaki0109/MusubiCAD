//! `musubicad lib`: list, show, search, verify and pin the part libraries of
//! one project (ADR-113, MCAD-P18-008). The operations live in
//! `opencad_desktop::libraries` (ADR-114), shared with the Agent API, MCP and
//! the desktop app; this module only parses the command line.

use std::path::Path;

use opencad_core::{OpenCadError, Result};
use opencad_desktop::libraries::{
    list_libraries, pin_library, search_libraries, show_entry, verify_libraries,
};

const USAGE: &str = "usage: musubicad lib <list | show <nickname:entry> | search <text> | \
verify [nickname] | pin <nickname>> [--project-root DIR]";

/// `musubicad lib ...`; the project root defaults to the current directory.
pub fn cmd_lib(args: Vec<String>) -> Result<()> {
    let mut project_root = String::from(".");
    let mut positional = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--project-root" {
            project_root = args.next().ok_or_else(|| OpenCadError::validation(USAGE))?;
        } else {
            positional.push(arg);
        }
    }
    let root = Path::new(&project_root);
    let print = |value: serde_json::Value| -> Result<()> {
        println!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    };
    match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => print(serde_json::to_value(list_libraries(root)?)?),
        ["show", reference] => print(serde_json::to_value(show_entry(root, reference)?)?),
        ["search", words @ ..] if !words.is_empty() => print(serde_json::to_value(
            search_libraries(root, &words.join(" "))?,
        )?),
        ["verify"] | ["verify", _] => {
            let report = verify_libraries(root, positional.get(1).map(String::as_str))?;
            print(serde_json::to_value(&report)?)?;
            if report.passed {
                Ok(())
            } else {
                Err(OpenCadError::validation("library verification failed"))
            }
        }
        ["pin", nickname] => print(serde_json::to_value(pin_library(root, nickname)?)?),
        _ => Err(OpenCadError::validation(USAGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_arguments_are_refused() {
        assert!(cmd_lib(vec!["frobnicate".into()]).is_err());
        assert!(cmd_lib(vec!["show".into()]).is_err());
        assert!(cmd_lib(vec!["list".into(), "--project-root".into()]).is_err());
    }
}
