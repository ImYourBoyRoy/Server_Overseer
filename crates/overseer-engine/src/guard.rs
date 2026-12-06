//! Check an apt plan against the policy before anything is applied (port of `guards.py`).

use crate::apt::{AptAction, dpkg_compare};
use crate::host::Host;
use crate::policy::Policy;
use regex::RegexBuilder;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub stage: String,
    /// "limit", "forbidden-install" or "protected-removal".
    pub kind: String,
    pub package: String,
    pub detail: String,
    pub rule: String,
    /// The package is not installed now: the plan would add it.
    pub new_install: bool,
}

impl Violation {
    pub fn hint(&self) -> String {
        let bare = self.package.split(':').next().unwrap_or(&self.package);
        match (self.kind.as_str(), self.new_install) {
            ("limit", true) => format!("find out what pulls it in (apt-cache rdepends {bare}), or relax the limit"),
            ("limit", false) => format!("to keep {} at its current version, add the rule: hold {bare}", self.package),
            ("forbidden-install", _) => "find out what pulls it in (apt-cache rdepends), or drop the forbid rule if intended".to_string(),
            _ => "remove the protect rule, or find out why APT wants to remove it".to_string(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"stage": self.stage, "kind": self.kind, "package": self.package, "detail": self.detail, "rule": self.rule, "hint": self.hint()})
    }
}

pub fn check_plan(policy: &Policy, stage: &str, actions: &[AptAction], host: &dyn Host) -> Vec<Violation> {
    let mut found = Vec::new();
    let v = |kind: &str, a: &AptAction, detail: String, rule: String, new_install: bool| Violation {
        stage: stage.into(),
        kind: kind.into(),
        package: a.package.clone(),
        detail,
        rule,
        new_install,
    };
    for action in actions {
        if action.kind == "Inst"
            && let Some(new) = action.new.as_deref().filter(|n| !n.is_empty())
        {
            for limit in policy.limits_for(&action.package) {
                if !dpkg_compare(host, new, limit.operator, &limit.version) {
                    let detail = format!("would install {new}, outside limit {} {}", limit.symbol, limit.version);
                    found.push(v("limit", action, detail, limit.where_.clone(), action.old.as_deref().is_none_or(str::is_empty)));
                }
            }
        }
        if action.kind == "Inst" && action.old.as_deref().is_none_or(str::is_empty) && policy.is_forbidden(&action.package) {
            found.push(v(
                "forbidden-install",
                action,
                "would be newly installed but is forbidden".into(),
                policy.source.clone().unwrap_or_else(|| "policy".into()),
                false,
            ));
        }
        if matches!(action.kind.as_str(), "Remv" | "Purg") && policy.is_protected(&action.package) {
            found.push(v(
                "protected-removal",
                action,
                "would be removed but is protected".into(),
                policy.source.clone().unwrap_or_else(|| "policy".into()),
                false,
            ));
        }
    }
    found
}

/// The first `block-unattended-full-if-pci` pattern that matches the hardware listing (case-insensitive search).
pub fn matching_pci_rule(policy: &Policy, hardware_text: &str) -> Option<String> {
    policy
        .block_unattended_full_pci
        .iter()
        .find(|p| RegexBuilder::new(p).case_insensitive(true).build().is_ok_and(|re| re.is_match(hardware_text)))
        .cloned()
}
