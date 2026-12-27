//! MCAD-P17-055: findings of the parts in a regenerated assembly.

use std::collections::BTreeMap;

use opencad_core::ValidationMessage;

use crate::regen::AssemblyRegenReport;

/// Instances named in one message; the rest are counted.
const NAMED: usize = 3;

/// Warnings of placed parts, such as cuts that miss their body, by the
/// instances that have them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstanceWarnings {
    /// Part document, code and message of a part to its instance paths.
    found: BTreeMap<(String, String, String), Vec<String>>,
}

impl AssemblyRegenReport {
    /// Warnings of every part that regenerated, through nested assemblies.
    pub fn part_warnings(&self) -> InstanceWarnings {
        let mut found: BTreeMap<_, Vec<String>> = BTreeMap::new();
        for leaf in &self.scene.leaves {
            let path: Vec<&str> = leaf.instance_path.iter().map(|id| id.as_str()).collect();
            for warning in &leaf.warnings {
                let key = (
                    leaf.source_doc.as_str().to_string(),
                    warning.code.clone(),
                    warning.message.clone(),
                );
                found.entry(key).or_default().push(path.join("/"));
            }
        }
        InstanceWarnings { found }
    }
}

impl InstanceWarnings {
    /// Only what `before` does not have for the same instance.
    pub fn since(mut self, before: &Self) -> Self {
        for (key, paths) in &mut self.found {
            if let Some(known) = before.found.get(key) {
                paths.retain(|path| !known.contains(path));
            }
        }
        self.found.retain(|_, paths| !paths.is_empty());
        self
    }

    /// One message for each finding of a part, naming its instances.
    pub fn messages(&self) -> Vec<ValidationMessage> {
        self.found
            .iter()
            .map(|((_, code, message), paths)| {
                let names: Vec<_> = paths.iter().take(NAMED).map(|p| format!("'{p}'")).collect();
                let more = match paths.len().saturating_sub(NAMED) {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                let noun = if paths.len() == 1 {
                    "instance"
                } else {
                    "instances"
                };
                let text = format!("{noun} {}{more}: {message}", names.join(", "));
                ValidationMessage::warning(code.clone(), text).with_target(paths[0].clone())
            })
            .collect()
    }
}
