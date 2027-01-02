//! The capability grammar (SPEC.md §6): `effect × capability × scope`,
//! pattern match, attenuation check, and — what the C layer never had —
//! provenance.
//!
//! The name grammar is exactly `dvs_holds`/`dvs_may_grant` from
//! `aloecraft-org/diluvium` `src/dvs.c`, and stays differentially testable
//! against them: with no `deny` grants anywhere, [`CapSet::holds`] and
//! [`CapSet::may_grant`] reduce to those two functions. `deny` and scopes are
//! the Capabilities.md extension DRT implements first.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Does `held` imply `want`?
///
/// Exact match, or a trailing `*` that covers a prefix — the one pattern the
/// design already shows (`queue:work/*`, `host:fs/*`) and nothing more. A `*`
/// in the middle is not a pattern, it is a literal, because inventing a glob
/// here would be designing the future work rather than leaving room for it.
///
/// A bare `"*"` is a literal name matching only itself, never a wildcard: a
/// zero-length prefix would match everything, and worse, it could be reached
/// by *attenuation* (a parent holding `"**"` implies the want `"*"`), letting
/// a grant widen — a break in the model rather than a sharp edge. Ported from
/// `implies()` in `dvs.c`; keep the two in agreement until diluvium deletes
/// its copy.
pub fn implies(held: &str, want: &str) -> bool {
    let held = held.as_bytes();
    let want = want.as_bytes();
    let n = held.len();
    if n > 1 && held[n - 1] == b'*' {
        let prefix = &held[..n - 1];
        return want.len() >= prefix.len() && &want[..prefix.len()] == prefix;
    }
    held == want
}

/// The capability name a hostcall's `call` field is gated by: `host:` plus
/// the call name, so `host:fs/*` covers `fs/read` the way `queue:work/*`
/// covers queue names (doc/Hostcall.md).
pub fn call_capability(call: &str) -> String {
    format!("host:{call}")
}

/// Grant or deny. `dvs.c` has grants only; `deny` is the Capabilities.md
/// extension, and attenuation treats it asymmetrically: allows may only
/// shrink, denies may only grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Grant,
    Deny,
}

/// A scope: what a grant *applies to*. Opaque here — a tagged value each
/// capability validates via its declared [`ScopeType`], not free
/// polymorphism. A directory, a CIDR, a key, a port range are all scopes;
/// which shapes qualify a given capability is that capability's declaration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Scope(pub rmpv::Value);

/// A scope is any value: the capability's declared [`ScopeType`] decides
/// what shape qualifies, and that is validated, not described here.
#[cfg(feature = "schemars")]
impl schemars::JsonSchema for Scope {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Scope".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "What a grant applies to: a value whose shape the capability declares (Capabilities.md)."
        })
    }
}

/// A grant is `effect × capability × scope` (Capabilities.md §1). Scope is
/// optional with a sane default on purpose: mandatory scope on every grant is
/// friction, and friction is what gets hacked around.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Grant {
    #[serde(default = "default_effect")]
    pub effect: Effect,
    /// The capability name or trailing-`*` pattern: `host:time`, `host:fs/*`,
    /// `queue:work/*`, `lifecycle`.
    pub capability: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

fn default_effect() -> Effect {
    Effect::Grant
}

impl Grant {
    // Named for the effect it carries, like `deny` below; the type sharing
    // the word is the point, not an accident the lint suspects.
    #[allow(clippy::self_named_constructors)]
    pub fn grant(capability: impl Into<String>) -> Self {
        Grant {
            effect: Effect::Grant,
            capability: capability.into(),
            scope: None,
        }
    }

    pub fn deny(capability: impl Into<String>) -> Self {
        Grant {
            effect: Effect::Deny,
            capability: capability.into(),
            scope: None,
        }
    }

    pub fn with_scope(mut self, scope: rmpv::Value) -> Self {
        self.scope = Some(Scope(scope));
        self
    }
}

/// Who a capability set belongs to or was granted by: an instance, the
/// process root, an SSH principal — all nodes in one provenance tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Principal(pub String);

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why an attenuation was refused. Worded to be surfaced directly: a refusal
/// names the grant, never a bare `denied`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttenuationError {
    #[error(
        "'{capability}' is not covered by any grant the parent holds; a grant may only narrow"
    )]
    NotHeldByParent { capability: String },
    #[error("the parent denies '{capability}' and the child does not; a deny may only grow")]
    DenyDropped { capability: String },
    #[error("'{capability}': {detail}; a scope may only narrow")]
    ScopeNotHeld { capability: String, detail: String },
}

/// A narrowing rule: does `child`, stated on `capability`, fit inside
/// `parent`, the scope on a covering parent grant (`None` for none)?
pub type Narrows<'a> = dyn Fn(&str, Option<&Scope>, &Scope) -> Result<(), String> + 'a;

/// The narrowing rule a capability with no rule of its own gets: a child
/// may restate exactly the scope a parent grant carries, and nothing else.
/// Safe whatever the scope means, and enough to pass a scope on unchanged,
/// so a connector can take a rule of its own later without anything
/// written against this one breaking.
pub fn identical_scope(parent: Option<&Scope>, child: &Scope) -> Result<(), String> {
    if parent == Some(child) {
        Ok(())
    } else {
        Err("this capability takes no scope narrower than its parent's, only the same one".into())
    }
}

/// An instance's capability set with its provenance: who granted it,
/// attenuated from what, back to the process root. Inspectable means
/// provable (SPEC.md §6).
///
/// [`CapSet::holder`] is the other half of [`Principal`]'s stated meaning --
/// "who a capability set belongs to *or* was granted by". Provenance has
/// always recorded the granter; the holder is who the set *is*, which is what
/// lets a hostcall answered by the dispatcher know which node is asking
/// without a second identity channel threaded through every connector. It is
/// optional because a set built for a single-program run has no tree to have
/// a position in.
#[derive(Debug, Clone)]
pub struct CapSet {
    grants: Vec<Grant>,
    provenance: Provenance,
    holder: Option<Principal>,
}

#[derive(Debug, Clone)]
pub enum Provenance {
    /// The process root: the ceiling, granted by config rather than a parent.
    Root,
    Granted {
        by: Principal,
        from: Arc<CapSet>,
    },
}

impl CapSet {
    /// The root of a provenance tree — the ceiling the process config sets.
    pub fn root(grants: Vec<Grant>) -> Arc<Self> {
        Arc::new(CapSet {
            grants,
            provenance: Provenance::Root,
            holder: None,
        })
    }

    /// [`CapSet::root`] for a set that belongs to a named node. `drt run` has
    /// no tree and uses `root`; a swarm's root node has a position and says
    /// so.
    pub fn root_held_by(holder: Principal, grants: Vec<Grant>) -> Arc<Self> {
        Arc::new(CapSet {
            grants,
            provenance: Provenance::Root,
            holder: Some(holder),
        })
    }

    pub fn grants(&self) -> &[Grant] {
        &self.grants
    }

    /// Whose set this is, when it belongs to something nameable.
    pub fn holder(&self) -> Option<&Principal> {
        self.holder.as_ref()
    }

    /// Does this set hold `want`? At least one grant implies it and no deny
    /// implies it. With no denies present this is `dvs_holds`.
    pub fn holds(&self, want: &str) -> bool {
        let denied = self
            .grants
            .iter()
            .any(|g| g.effect == Effect::Deny && implies(&g.capability, want));
        !denied
            && self
                .grants
                .iter()
                .any(|g| g.effect == Effect::Grant && implies(&g.capability, want))
    }

    /// Attenuation only, no exceptions: granting is holding. A parent may
    /// pass on anything it holds, exactly or narrowed, and nothing else —
    /// this is what makes the privilege hierarchy structural instead of
    /// conventional. Identical to `dvs_may_grant`.
    pub fn may_grant(&self, capability: &str) -> bool {
        self.holds(capability)
    }

    /// Derive a child set, checking attenuation — the only rule in the
    /// system, applied identically whether the parent is the process root or
    /// another instance. Every child `grant` must be covered by a parent
    /// grant ([`CapSet::may_grant`] on its name or pattern), and every parent
    /// `deny` must still be covered by a child deny.
    pub fn attenuate(
        self: &Arc<Self>,
        by: Principal,
        grants: Vec<Grant>,
    ) -> Result<Arc<CapSet>, AttenuationError> {
        self.attenuate_held_by(None, by, grants)
    }

    /// [`CapSet::attenuate`] recording who the child set belongs to. Same
    /// rule, same refusals; the holder is carried rather than checked, because
    /// a name is not an authority.
    pub fn attenuate_held_by(
        self: &Arc<Self>,
        holder: Option<Principal>,
        by: Principal,
        grants: Vec<Grant>,
    ) -> Result<Arc<CapSet>, AttenuationError> {
        self.attenuate_scoped(holder, by, grants, &|_, parent, child| {
            identical_scope(parent, child)
        })
    }

    /// [`CapSet::attenuate_held_by`], with scopes attenuated as names are.
    ///
    /// A child grant that states a scope needs a parent grant that covers
    /// its name *and* whose scope `narrows` says the child's fits inside:
    /// `narrows(capability, parent_scope, child_scope)`. What "fits inside"
    /// means is the capability's to say (a subtree for `fs`), so the rule
    /// is handed in; [`identical_scope`] is the one for a capability that
    /// has none.
    ///
    /// A child grant that states no scope keeps its parent's: it becomes
    /// one grant per covering parent grant, each with that grant's scope
    /// or none. Naming a capability therefore never reaches further than
    /// the parent reached with it, and a program that named capabilities
    /// before scopes could be stated is unchanged by it.
    pub fn attenuate_scoped(
        self: &Arc<Self>,
        holder: Option<Principal>,
        by: Principal,
        grants: Vec<Grant>,
        narrows: &Narrows<'_>,
    ) -> Result<Arc<CapSet>, AttenuationError> {
        let mut out: Vec<Grant> = Vec::with_capacity(grants.len());
        let push = |out: &mut Vec<Grant>, g: Grant| {
            if !out.contains(&g) {
                out.push(g);
            }
        };
        for g in grants {
            if g.effect == Effect::Deny {
                push(&mut out, g);
                continue;
            }
            if !self.may_grant(&g.capability) {
                return Err(AttenuationError::NotHeldByParent {
                    capability: g.capability,
                });
            }
            let covering = self
                .grants
                .iter()
                .filter(|p| p.effect == Effect::Grant && implies(&p.capability, &g.capability));
            match &g.scope {
                None => {
                    for parent in covering {
                        push(
                            &mut out,
                            Grant {
                                effect: Effect::Grant,
                                capability: g.capability.clone(),
                                scope: parent.scope.clone(),
                            },
                        );
                    }
                }
                Some(child) => {
                    let mut why = None;
                    let fits = covering.into_iter().any(|parent| {
                        match narrows(&g.capability, parent.scope.as_ref(), child) {
                            Ok(()) => true,
                            Err(e) => {
                                why.get_or_insert(e);
                                false
                            }
                        }
                    });
                    if !fits {
                        return Err(AttenuationError::ScopeNotHeld {
                            capability: g.capability,
                            detail: why.unwrap_or_else(|| "no parent grant covers it".into()),
                        });
                    }
                    push(&mut out, g);
                }
            }
        }
        let grants = out;
        for parent_deny in self.grants.iter().filter(|g| g.effect == Effect::Deny) {
            let covered = grants
                .iter()
                .filter(|g| g.effect == Effect::Deny)
                .any(|child| implies(&child.capability, &parent_deny.capability));
            if !covered {
                return Err(AttenuationError::DenyDropped {
                    capability: parent_deny.capability.clone(),
                });
            }
        }
        Ok(Arc::new(CapSet {
            grants,
            provenance: Provenance::Granted {
                by,
                from: Arc::clone(self),
            },
            holder,
        }))
    }

    /// The provenance chain, this set first, back to the process root. Each
    /// step is (granting principal, the set it attenuated from).
    pub fn chain(&self) -> impl Iterator<Item = (&Principal, &CapSet)> {
        let mut cursor = Some(self);
        std::iter::from_fn(move || match &cursor.take()?.provenance {
            Provenance::Root => None,
            Provenance::Granted { by, from } => {
                cursor = Some(from);
                Some((by, from.as_ref()))
            }
        })
    }
}

/// A capability's scope-type declaration (SPEC.md §5): defining a capability
/// includes defining what scopes qualify it. Validation runs **at startup, by
/// name** — a malformed or ill-scoped grant is a named refusal then, never a
/// mystifying `denied` at first call.
pub trait ScopeType: Send + Sync {
    /// e.g. "a directory path", for the startup error message.
    fn describe(&self) -> &str;
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String>;
}

impl ScopeType for Box<dyn ScopeType> {
    fn describe(&self) -> &str {
        (**self).describe()
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        (**self).validate(scope)
    }
}

/// A scope-type that accepts an absent scope and nothing else — for
/// capabilities that have nothing to scope (e.g. `host:time`).
pub struct NoScope;

impl ScopeType for NoScope {
    fn describe(&self) -> &str {
        "no scope"
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        match scope {
            None => Ok(()),
            Some(_) => Err("takes no scope".into()),
        }
    }
}

/// A scope that does not fit the capability it was written for. Raised
/// from two places — validating a config's grants, and wiring a connector —
/// so the wording names the capability and the fix rather than guessing
/// which of the two the reader was looking at.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("'{capability}': {detail} (expected {expected})")]
pub struct ScopeError {
    pub capability: String,
    pub expected: String,
    pub detail: String,
}

/// The scope-type registry: capability pattern → declared scope-type.
/// Connectors register their declarations here; [`ScopeRegistry::validate`]
/// is the startup gate.
#[derive(Default)]
pub struct ScopeRegistry {
    types: BTreeMap<String, Box<dyn ScopeType>>,
}

impl ScopeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Declare the scope-type for a capability name or trailing-`*` pattern.
    pub fn declare(&mut self, capability: impl Into<String>, ty: impl ScopeType + 'static) {
        self.types.insert(capability.into(), Box::new(ty));
    }

    /// Validate every grant in a config against the declarations. Grants for
    /// capabilities with no declaration pass — the registry gates shape, not
    /// existence; whether a capability is *wired* is the connector registry's
    /// question.
    pub fn validate(&self, grants: &[Grant]) -> Result<(), ScopeError> {
        for g in grants {
            for (pattern, ty) in &self.types {
                if implies(pattern, &g.capability) {
                    ty.validate(g.scope.as_ref()).map_err(|detail| ScopeError {
                        capability: g.capability.clone(),
                        expected: ty.describe().to_string(),
                        detail,
                    })?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A holder is carried, never checked. Naming a node does not grant it
    /// anything, and the attenuation refusals are the same either way.
    #[test]
    fn a_holder_travels_with_the_set_and_changes_no_rule() {
        let root = CapSet::root_held_by(Principal("root".into()), vec![Grant::grant("host:fs/*")]);
        assert_eq!(root.holder().unwrap().0, "root");

        let child = root
            .attenuate_held_by(
                Some(Principal("root/intake".into())),
                Principal("root".into()),
                vec![Grant::grant("host:fs/read")],
            )
            .expect("narrowing is allowed");
        assert_eq!(child.holder().unwrap().0, "root/intake");
        assert!(child.holds("host:fs/read"));
        assert!(!child.holds("host:exec/run"));

        // And a name buys nothing: the same attenuation is refused the same
        // way whatever the child is called.
        let e = root
            .attenuate_held_by(
                Some(Principal("root/privileged".into())),
                Principal("root".into()),
                vec![Grant::grant("host:exec/run")],
            )
            .unwrap_err();
        assert!(matches!(e, AttenuationError::NotHeldByParent { .. }), "{e}");

        // A set with no tree to sit in has no holder, which `drt run` is.
        assert!(CapSet::root(vec![]).holder().is_none());
    }

    /// The cases `implies()` in dvs.c is written around; keep in lockstep.
    #[test]
    fn implies_matches_dvs_semantics() {
        assert!(implies("queue:work/jobs", "queue:work/jobs"));
        assert!(!implies("queue:work/jobs", "queue:work"));
        assert!(implies("queue:work/*", "queue:work/jobs"));
        assert!(implies("queue:work/*", "queue:work/"));
        assert!(implies("host:fs/*", "host:fs/read"));
        assert!(!implies("host:fs/read", "host:fs/*"));
        // A pattern implies a narrower pattern: attenuation over patterns.
        assert!(implies("host:fs/*", "host:fs/read/*"));
        // The bare "*" is a literal, matching only itself...
        assert!(!implies("*", "host:time"));
        assert!(implies("*", "*"));
        // ...and "**" is a prefix pattern over names starting with '*', which
        // does imply the literal "*" — the widening dvs.c documents and
        // forecloses by making "*" powerless, not by special-casing "**".
        assert!(implies("**", "*"));
        assert!(!implies("", "anything"));
        assert!(implies("a*", "abc"));
    }

    #[test]
    fn holds_reduces_to_dvs_holds_without_denies() {
        let set = CapSet::root(vec![Grant::grant("host:fs/*"), Grant::grant("lifecycle")]);
        assert!(set.holds("host:fs/read"));
        assert!(set.holds("lifecycle"));
        assert!(!set.holds("host:exec"));
        assert!(set.may_grant("host:fs/write"));
        assert!(!set.may_grant("host:sql/query"));
    }

    #[test]
    fn deny_beats_grant() {
        let set = CapSet::root(vec![
            Grant::grant("host:fs/*"),
            Grant::deny("host:fs/secret/*"),
        ]);
        assert!(set.holds("host:fs/read"));
        assert!(!set.holds("host:fs/secret/key"));
    }

    #[test]
    fn attenuation_narrows_only() {
        let root = CapSet::root(vec![Grant::grant("host:fs/*")]);
        let child = root
            .attenuate(
                Principal("root-program".into()),
                vec![Grant::grant("host:fs/read/*")],
            )
            .unwrap();
        assert!(child.holds("host:fs/read/a"));
        assert!(!child.holds("host:fs/write"));
        let widened = child.attenuate(
            Principal("child".into()),
            vec![Grant::grant("host:fs/write")],
        );
        assert_eq!(
            widened.unwrap_err(),
            AttenuationError::NotHeldByParent {
                capability: "host:fs/write".into()
            }
        );
    }

    #[test]
    fn attenuation_keeps_denies() {
        let root = CapSet::root(vec![
            Grant::grant("host:fs/*"),
            Grant::deny("host:fs/secret"),
        ]);
        // Dropping the deny would widen: refused.
        let dropped = root.attenuate(Principal("p".into()), vec![Grant::grant("host:fs/*")]);
        assert_eq!(
            dropped.unwrap_err(),
            AttenuationError::DenyDropped {
                capability: "host:fs/secret".into()
            }
        );
        // Carrying it (or a wider deny) is fine.
        let kept = root
            .attenuate(
                Principal("p".into()),
                vec![Grant::grant("host:fs/*"), Grant::deny("host:fs/secret*")],
            )
            .unwrap();
        assert!(!kept.holds("host:fs/secret"));
    }

    #[test]
    fn provenance_chains_to_root() {
        let root = CapSet::root(vec![Grant::grant("host:*")]);
        let a = root
            .attenuate(Principal("root".into()), vec![Grant::grant("host:fs/*")])
            .unwrap();
        let b = a
            .attenuate(
                Principal("agent-1".into()),
                vec![Grant::grant("host:fs/read")],
            )
            .unwrap();
        let grantors: Vec<_> = b.chain().map(|(p, _)| p.0.clone()).collect();
        assert_eq!(grantors, ["agent-1", "root"]);
        assert_eq!(root.chain().count(), 0);
    }

    struct PathScope;
    impl ScopeType for PathScope {
        fn describe(&self) -> &str {
            "a directory path"
        }
        fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
            match scope {
                Some(Scope(v)) if v.is_str() => Ok(()),
                Some(_) => Err("scope is not a string".into()),
                None => Err("scope is required".into()),
            }
        }
    }

    #[test]
    fn ill_scoped_grants_fail_at_startup_by_name() {
        let mut reg = ScopeRegistry::new();
        reg.declare("host:fs/*", PathScope);
        reg.declare("host:time*", NoScope);

        let good = [
            Grant::grant("host:fs/read").with_scope("data/".into()),
            Grant::grant("host:time"),
            Grant::grant("something:undeclared"),
        ];
        assert_eq!(reg.validate(&good), Ok(()));

        let missing = [Grant::grant("host:fs/read")];
        let err = reg.validate(&missing).unwrap_err();
        assert_eq!(err.capability, "host:fs/read");
        assert!(err.to_string().contains("a directory path"));

        let extra = [Grant::grant("host:time").with_scope("nope".into())];
        assert!(reg.validate(&extra).is_err());
    }
}

// depth: the peer family, reserved
//
// A cross-peer write is a queue write with an identity attached, and a node
// may make one only if it holds a cap naming the peer. The family is
// declared here so that a grant naming it has one spelling and one scope
// rule from the start; nothing this round grants it, and no hostcall reads
// it. `doc/Peers.md` says what lands when the slice does.

/// The capability family naming a peer: `host:peer/<role>`.
///
/// `<role>` is the role a `project.json` declares and a `consent.json`
/// binds, not a root id and not a plugin name. A cap names what this root
/// calls the peer; which peer that is stays the operator's to say, so a
/// root can be moved to a different box without its caps changing.
pub const PEER_FAMILY: &str = "host:peer/*";

/// The grant a node would hold to write to `role`.
///
/// Here rather than at a call site so that the one spelling of a peer
/// capability lives with the family that defines it.
pub fn peer_capability(role: &str) -> String {
    format!("host:peer/{role}")
}

/// The scope-type for [`PEER_FAMILY`]: absent, and nothing else, **for
/// now**.
///
/// A peer grant will almost certainly want to narrow to particular queues,
/// and that shape is not settled. Refusing every scope is the reserved
/// form: a scope written today cannot be silently misread tomorrow by a
/// drt that has since decided what one means. The refusal says so rather
/// than saying "malformed", because an author writing one is early, not
/// wrong.
pub struct PeerScope;

impl ScopeType for PeerScope {
    fn describe(&self) -> &str {
        "no scope yet; narrowing a peer grant to particular queues is not settled"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        match scope {
            None => Ok(()),
            Some(_) => Err(
                "a peer grant takes no scope in this build: which queues a cap may narrow to is \
                 not settled, and a scope accepted now could mean something else later"
                    .into(),
            ),
        }
    }
}

#[cfg(test)]
mod peer_tests {
    use super::*;

    #[test]
    fn a_peer_grant_names_the_role_and_takes_no_scope_yet() {
        assert_eq!(peer_capability("db"), "host:peer/db");

        let mut registry = ScopeRegistry::new();
        registry.declare(PEER_FAMILY, PeerScope);

        registry
            .validate(&[Grant::grant(peer_capability("db"))])
            .expect("a bare peer grant is well-formed");

        let scoped = Grant {
            scope: Some(Scope(rmpv::Value::Map(vec![]))),
            ..Grant::grant(peer_capability("db"))
        };
        let e = registry
            .validate(&[scoped])
            .expect_err("a scope on a peer grant is refused while its shape is unsettled");
        assert!(e.to_string().contains("not settled"), "{e}");
    }

    /// The family covers any role, so declaring it once answers for all of
    /// them.
    #[test]
    fn the_family_pattern_covers_every_role() {
        let mut registry = ScopeRegistry::new();
        registry.declare(PEER_FAMILY, PeerScope);
        for role in ["db", "webauthn", "mail"] {
            let scoped = Grant {
                scope: Some(Scope(rmpv::Value::Boolean(true))),
                ..Grant::grant(peer_capability(role))
            };
            assert!(
                registry.validate(&[scoped]).is_err(),
                "{role} is covered by the family pattern"
            );
        }
    }

    /// A prefix rule for the tests below: a child scope fits when it is a
    /// string starting with the parent's, and an unscoped parent holds all.
    fn under(_: &str, parent: Option<&Scope>, child: &Scope) -> Result<(), String> {
        let child = child.0.as_str().ok_or("not a string")?;
        match parent {
            None => Ok(()),
            Some(Scope(p)) if p.as_str().is_some_and(|p| child.starts_with(p)) => Ok(()),
            Some(_) => Err(format!("'{child}' is outside the parent's scope")),
        }
    }

    fn root_node(grants: Vec<Grant>) -> Arc<CapSet> {
        CapSet::root_held_by(Principal("root".into()), grants)
    }

    fn spawn(parent: &Arc<CapSet>, grants: Vec<Grant>) -> Result<Arc<CapSet>, AttenuationError> {
        parent.attenuate_scoped(
            Some(Principal("root/c".into())),
            Principal("root".into()),
            grants,
            &under,
        )
    }

    /// Issue 172: a child names a scope inside its parent's and gets it;
    /// one outside, or one under a grant the rule refuses, is refused by
    /// the capability's name.
    #[test]
    fn a_child_scope_must_fit_inside_its_parents() {
        let root = root_node(vec![Grant::grant("host:fs/*").with_scope("box/".into())]);
        let child = spawn(
            &root,
            vec![Grant::grant("host:fs/read").with_scope("box/in/".into())],
        )
        .expect("a subtree narrows");
        assert_eq!(child.grants()[0].scope, Some(Scope("box/in/".into())));

        let e = spawn(
            &root,
            vec![Grant::grant("host:fs/read").with_scope("etc/".into())],
        )
        .unwrap_err();
        match e {
            AttenuationError::ScopeNotHeld { capability, detail } => {
                assert_eq!(capability, "host:fs/read");
                assert!(detail.contains("outside"), "{detail}");
            }
            other => panic!("{other}"),
        }

        // And at any depth: the grandchild is held to the child's scope,
        // not the root's.
        let e = spawn(
            &child,
            vec![Grant::grant("host:fs/read").with_scope("box/out/".into())],
        )
        .unwrap_err();
        assert!(matches!(e, AttenuationError::ScopeNotHeld { .. }), "{e}");
    }

    /// Naming a capability keeps every scope the parent held it under, and
    /// an unscoped parent grant stays unscoped: nothing widens and nothing
    /// written before scopes could be stated changes.
    #[test]
    fn a_name_without_a_scope_keeps_its_parents() {
        let root = root_node(vec![
            Grant::grant("host:fs/*").with_scope("a/".into()),
            Grant::grant("host:fs/read").with_scope("b/".into()),
            Grant::grant("host:time"),
        ]);
        let child = spawn(
            &root,
            vec![Grant::grant("host:fs/read"), Grant::grant("host:time")],
        )
        .unwrap();
        let scopes: Vec<_> = child
            .grants()
            .iter()
            .map(|g| (&g.capability[..], g.scope.clone()))
            .collect();
        assert_eq!(
            scopes,
            [
                ("host:fs/read", Some(Scope("a/".into()))),
                ("host:fs/read", Some(Scope("b/".into()))),
                ("host:time", None),
            ]
        );
    }

    /// With no rule of its own a capability passes its scope on only as it
    /// is, which is what `attenuate_held_by` does.
    #[test]
    fn with_no_rule_only_the_same_scope_passes() {
        let root = root_node(vec![
            Grant::grant("host:crypto/derive").with_scope("room:*".into())
        ]);
        let same = vec![Grant::grant("host:crypto/derive").with_scope("room:*".into())];
        assert!(root.attenuate(Principal("root".into()), same).is_ok());
        let other = vec![Grant::grant("host:crypto/derive").with_scope("room:1".into())];
        let e = root.attenuate(Principal("root".into()), other).unwrap_err();
        assert!(matches!(e, AttenuationError::ScopeNotHeld { .. }), "{e}");
    }
}
