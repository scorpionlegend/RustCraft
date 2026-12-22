//! Capability sandboxing for native plugins.
//!
//! Plugin capability names declared in the RCPL descriptor map onto the same
//! [`Capability`] rules that gate built-in tools. Unknown names are refused:
//! a plugin never gets more than the user approved.

use std::collections::BTreeSet;

use rustcraft_core::permissions::{Capability, PermissionLevel, PermissionManager};

/// IDE capability exercised by a plugin capability name.
///
/// `None` means the name is not part of RustCraft's vocabulary and the plugin
/// must not be granted it.
pub fn ide_capability(name: &str) -> Option<Capability> {
    match name {
        "filesystem.read" => Some(Capability::ReadFiles),
        "project.search" => Some(Capability::SearchProject),
        "cargo.inspect" => Some(Capability::InspectCargoConfig),
        "filesystem.write" => Some(Capability::EditFiles),
        "cargo.dependencies" => Some(Capability::AddDependencies),
        "filesystem.delete" => Some(Capability::DeleteFiles),
        "command.execute" => Some(Capability::ExecuteCommand),
        "cargo.build" => Some(Capability::RunCargoBuild),
        "cargo.test" => Some(Capability::RunCargoTest),
        "documentation.access" => Some(Capability::AccessDocumentation),
        _ => None,
    }
}

/// The granted set for `requested` under `permissions`.
///
/// Every requested name must be known and its capability must be `Allow`.
/// Anything else (unknown name, `Ask` or `Deny`) is returned as missing so
/// activation fails closed instead of prompting without a UI.
pub fn approved_capabilities(
    permissions: &PermissionManager,
    requested: &BTreeSet<String>,
) -> Result<BTreeSet<String>, Vec<String>> {
    let mut approved = BTreeSet::new();
    let mut missing = Vec::new();
    for name in requested {
        match ide_capability(name) {
            Some(capability) if permissions.decide(capability) == PermissionLevel::Allow => {
                approved.insert(name.clone());
            }
            _ => missing.push(name.clone()),
        }
    }
    if missing.is_empty() {
        Ok(approved)
    } else {
        Err(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mapped_capability_is_real_and_mapped_once() {
        let mut seen = BTreeSet::new();
        for name in [
            "filesystem.read",
            "project.search",
            "cargo.inspect",
            "filesystem.write",
            "cargo.dependencies",
            "filesystem.delete",
            "command.execute",
            "cargo.build",
            "cargo.test",
            "documentation.access",
        ] {
            let capability = ide_capability(name).expect(name);
            assert!(Capability::ALL.contains(&capability));
            assert!(seen.insert(capability), "{name} maps a capability twice");
        }
        assert_eq!(seen.len(), Capability::ALL.len(), "every capability is reachable");
        assert_eq!(ide_capability("filesystem.chmod"), None);
    }

    #[test]
    fn policy_grants_only_allowed_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = PermissionManager::new(dir.path());
        let requested = BTreeSet::from(["filesystem.read".to_owned()]);

        // ReadFiles is Allow by default.
        let approved = approved_capabilities(&permissions, &requested).unwrap();
        assert_eq!(approved, requested);

        // EditFiles defaults to Ask: refused, not silently granted.
        let requested = BTreeSet::from(["filesystem.write".to_owned()]);
        let missing = approved_capabilities(&permissions, &requested).unwrap_err();
        assert_eq!(missing, vec!["filesystem.write".to_owned()]);

        // Unknown names are always refused.
        let requested = BTreeSet::from(["filesystem.chmod".to_owned()]);
        assert!(approved_capabilities(&permissions, &requested).is_err());

        // An explicit Allow admits the capability.
        let mut rules = permissions.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Allow);
        permissions.set_rules(rules);
        let requested = BTreeSet::from(["filesystem.write".to_owned()]);
        assert!(approved_capabilities(&permissions, &requested).is_ok());
    }

    #[test]
    fn empty_requests_are_approved() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = PermissionManager::new(dir.path());
        assert_eq!(
            approved_capabilities(&permissions, &BTreeSet::new()).unwrap(),
            BTreeSet::new()
        );
    }
}
