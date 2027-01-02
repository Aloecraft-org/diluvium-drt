//! The fs connector: `host:fs/*` (SPEC.md §7).
//!
//! The scope is a **place** — one directory the host grants — and the
//! program names its files *inside* it. That split is the whole of
//! Capabilities.md §2: config carries the directory because that is a
//! machine fact, and the program carries the filename because that is an
//! application detail. A path that names or resolves outside the scope is
//! refused, symlinks included, because a jail that only checks the string
//! it was handed is not a jail.
//!
//! `access` decides whether the writing verbs are wired at all, and it
//! defaults to `read`: a connector that silently granted writes because
//! nobody said otherwise would be the wrong default in the one place it
//! matters.
//!
//! Reads and writes both refuse past `max_bytes`, host-side. A guest cannot
//! bound its own file sizes and the instruction budget does not reach the
//! filesystem, so this is the only bound there is.
//!
//! A command line grants differently, and [`PlacesScope`] is that: several
//! places instead of one, each a file or a directory with an access of its
//! own, and the program names a path the way the person typed it, relative
//! to where they typed it or absolute. `drt -Gfsr <path>` makes one, the
//! program file a command names is one, and `fs/claim` makes one out of a
//! word the person typed as an argument. A path in none of them is
//! `denied`, in those words, and never reported as missing: nobody looked.
//!
//! ## surface block
//!
//! - [`FsConnector`]: `fs/read`, `fs/write`, `fs/list`, `fs/remove`,
//!   `fs/move`, `fs/mkdir`, `fs/stat`, `fs/claim`.
//! - The three things a scope can grant, decided by [`Grant::parse`]:
//!   - a directory, [`FsScope`]: `"dir"` or `{scope, access, max_bytes}`,
//!     over the host's filesystem.
//!   - a volume, `{volume_file, volume, mount_point, access, max_bytes}`:
//!     an aloelite volume (feature `aloelite`, not in a page), opened and
//!     mounted at startup, with the same jail rooted at its `/`. `volume`
//!     defaults to [`DEFAULT_VOLUME`] and is made when the file has none of
//!     that name; `mount_point` defaults to the volume root.
//!   - places, [`PlacesScope`]: `{base, places: [{path, access}], typed,
//!     max_bytes}`, over the host's filesystem.
//! - What a grant may narrow a wiring to: [`Limit`], a grant scope of
//!   `"path"` or `{scope, access}`, a place named the way the program
//!   names its paths. A spawn checks it fits inside the parent's with
//!   [`Connector::narrows`]; each call is held to the caller's (issue 172).
//! - What a place allows: [`Access::parse`].
//! - Configurable: `DEFAULT_MAX_BYTES`, [`DEFAULT_VOLUME`], and the
//!   spellings of an access: [`ACCESS_READ`], [`ACCESS_WRITE`] (a place
//!   only) and [`ACCESS_READWRITE`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use drt_caps::{Scope, ScopeType};
use drt_connector::{Asker, CallError, CallResult, Connector};
use drt_platform::fs::Backend;

const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;
/// The volume a `volume_file` scope mounts when it names none: the same
/// name a page's cdn/fs.mjs uses, so a file moved between the two opens
/// the same tree.
pub const DEFAULT_VOLUME: &str = "drt";
/// The accesses a grant can carry. `read` and `readwrite` are the C host's
/// two spellings (`dhost.c`) and all a directory or a volume takes; a
/// place may also be `write`, somewhere a program leaves things and cannot
/// read them back. Public because a command line that grants a place
/// spells them the same way.
pub const ACCESS_READ: &str = "read";
pub const ACCESS_WRITE: &str = "write";
pub const ACCESS_READWRITE: &str = "readwrite";

/// What the host granted: a directory, how much of it, and how large a file
/// may be. Field names match discofetch's `cap6.host.lua` so a deployment
/// config ports across unchanged.
///
/// Public because it is the **jail**, and a second connector that grants a
/// directory must use this one rather than write its own: `data` reads
/// parquet and CSV out of a granted directory and needs exactly the same
/// answer to "is this path inside it", including the symlink case. A path
/// jail that exists twice is a path jail that is wrong once.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsScope {
    /// The granted directory. Programs name files within it.
    scope: PathBuf,
    /// `read` (the default) or `readwrite`. These are the C host's two
    /// spellings (`dhost.c`), and DRT accepts exactly them: a config that
    /// loads there loads here.
    #[serde(default)]
    access: Option<String>,
    /// Cap on a single file, both directions.
    #[serde(default)]
    max_bytes: Option<u64>,
}

impl FsScope {
    pub fn parse(scope: Option<&Scope>) -> Result<Self, String> {
        let Some(Scope(value)) = scope else {
            return Err("scope is required: name the directory this connector may use".into());
        };
        // A bare string is the ergonomic form; the map form carries options.
        let parsed: FsScope = if let Some(dir) = value.as_str() {
            FsScope {
                scope: PathBuf::from(dir),
                access: None,
                max_bytes: None,
            }
        } else {
            rmpv::ext::from_value(value.clone())
                .map_err(|e| format!("scope does not parse: {e}"))?
        };
        if parsed.scope.as_os_str().is_empty() {
            return Err("scope names no directory".into());
        }
        match parsed.access.as_deref() {
            None | Some("read") | Some("readwrite") => {}
            Some(other) => {
                return Err(format!(
                    "config.connectors.fs.access must be \"read\" or \
                     \"readwrite\" (got '{other}')"
                ))
            }
        }
        Ok(parsed)
    }

    pub fn writable(&self) -> bool {
        self.access.as_deref() == Some("readwrite")
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes.unwrap_or(DEFAULT_MAX_BYTES)
    }

    /// The granted directory, resolved. Checked at startup so a scope
    /// naming a directory that is not there fails by name at boot rather
    /// than as a puzzling error on first call.
    ///
    /// Resolved through the backend, not `std::fs`: the jail is the same
    /// jail over a disk and over a page's memory filesystem, and the
    /// backend is the only thing that differs (doc/Wasm.md §4.2).
    pub fn root(&self, fs: &dyn Backend) -> Result<PathBuf, String> {
        fs.canonicalize(&self.scope).map_err(|e| {
            format!(
                "scope directory {} cannot be resolved: {e}",
                self.scope.display()
            )
        })
    }

    /// Resolve a guest-supplied path inside the scope, or refuse.
    ///
    /// `must_exist` is false for writes, where the file is legitimately not
    /// there yet — then the *parent* is resolved instead, so a symlinked
    /// parent pointing out of the jail is still caught, and so is a link at
    /// the name itself, which a write would follow.
    pub fn resolve(
        &self,
        fs: &dyn Backend,
        rel: &str,
        must_exist: bool,
    ) -> Result<PathBuf, String> {
        self.locate(fs, rel, must_exist).map_err(Refusal::sentence)
    }

    /// [`FsScope::resolve`], saying which kind of no it is: the path is
    /// outside the scope, or it is inside and would not resolve.
    fn locate(&self, fs: &dyn Backend, rel: &str, must_exist: bool) -> Result<PathBuf, Refusal> {
        let root = self.root(fs).map_err(Refusal::Unresolved)?;
        let rel_path = Path::new(rel);
        if names_a_root(rel_path) {
            return Err(Refusal::Outside(format!(
                "'{rel}' is absolute; name a path inside the granted scope"
            )));
        }
        if rel.is_empty() {
            return Err(Refusal::Unresolved("the path is empty".into()));
        }
        // Lexically first: an escape reads the same whether or not the
        // target exists, which is a clearer message and one less thing a
        // probe can learn from the difference.
        if !lexically_within(&root, rel_path) {
            return Err(Refusal::Outside(outside(rel)));
        }
        let joined = root.join(rel_path);
        let resolved = if must_exist {
            fs.canonicalize(&joined)
                .map_err(|e| Refusal::Unresolved(format!("'{rel}': {e}")))?
        } else {
            let parent = joined
                .parent()
                .ok_or_else(|| Refusal::Unresolved(format!("'{rel}' has no parent directory")))?;
            let parent = fs.canonicalize(parent).map_err(|e| {
                Refusal::Unresolved(format!("'{rel}': the containing directory {e}"))
            })?;
            let name = joined
                .file_name()
                .ok_or_else(|| Refusal::Unresolved(format!("'{rel}' names no file")))?;
            let named = parent.join(name);
            if fs.is_symlink(&named) {
                fs.canonicalize(&named)
                    .map_err(|_| Refusal::Unresolved(dangling(rel)))?
            } else {
                named
            }
        };
        // And again on what the filesystem actually resolved to, which is
        // where a symlink pointing out of the jail is caught.
        if !resolved.starts_with(&root) {
            return Err(Refusal::Outside(outside(rel)));
        }
        Ok(resolved)
    }
}

/// Why a path was not resolved inside a scope.
enum Refusal {
    /// It names somewhere the scope does not reach.
    Outside(String),
    /// It is inside, and the filesystem would not resolve it.
    Unresolved(String),
}

impl Refusal {
    fn sentence(self) -> String {
        match self {
            Refusal::Outside(s) | Refusal::Unresolved(s) => s,
        }
    }
}

/// Does the path start at a root? `has_root` rather than `is_absolute`:
/// on `wasm32-unknown-unknown` std counts `/etc/hosts` as not absolute (it
/// is neither unix nor wasi there), and the jail's answer must not depend
/// on which target it is asked on. A prefix (`C:`) counts too.
fn names_a_root(path: &Path) -> bool {
    path.has_root() || path.is_absolute()
}

/// A link to something that is not there. Writing to it would make the
/// target, wherever that is, so it is not followed.
fn dangling(path: &str) -> String {
    format!("'{path}' goes through a link to something that is not there")
}

fn outside(rel: &str) -> String {
    format!(
        "'{rel}' resolves outside the granted scope; a program names files within what the \
         host granted, and nothing beyond it"
    )
}

/// Would joining `rel` onto `root` stay under it, folding `.` and `..`
/// without asking the filesystem? A `..` that would climb above the root is
/// what this catches, and it catches it whether or not the path exists.
fn lexically_within(root: &Path, rel: &Path) -> bool {
    use std::path::Component;
    let mut depth = 0i32;
    for part in rel.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::Normal(_) => depth += 1,
            // A root or prefix component inside a supposedly relative path.
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    let _ = root;
    true
}

/// The scope-type a directory-granting connector declares, so an
/// unresolvable scope is a startup refusal by name rather than a puzzling
/// error on first call. Public for the same reason [`FsScope`] is.
pub struct FsScopeType {
    fs: Arc<dyn Backend>,
}

impl FsScopeType {
    pub fn new(fs: Arc<dyn Backend>) -> Self {
        FsScopeType { fs }
    }
}

impl ScopeType for FsScopeType {
    fn describe(&self) -> &str {
        "a directory: \"path\", or {scope, access?: read|readwrite, max_bytes?}"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        // Resolving the directory here is the point: an unreadable or
        // missing scope is a startup refusal, by name.
        FsScope::parse(scope)?.root(&*self.fs).map(|_| ())
    }
}

/// The fs connector's own scope type: a directory, as [`FsScopeType`], or
/// a volume, opened and mounted here so a file that will not open is a
/// startup refusal by name.
struct GrantScopeType {
    fs: Arc<dyn Backend>,
    volumes: Arc<Volumes>,
}

impl ScopeType for GrantScopeType {
    fn describe(&self) -> &str {
        "a directory: \"path\", or {scope, access?: read|readwrite, max_bytes?}; or a volume: \
         {volume_file, volume?, mount_point?, access?, max_bytes?}; or places: \
         {base, places: [{path, access?}], typed?, max_bytes?}"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        Grant::parse(scope)?
            .open(&self.fs, &self.volumes, &Arc::default())?
            .check()
    }
}

/// What a scope grants.
pub enum Grant {
    Dir(FsScope),
    Volume(VolumeScope),
    Places(PlacesScope),
}

/// A grant, opened: what answers "may this call touch this path", and the
/// filesystem the answer is about.
enum Jail {
    /// One directory, and paths inside it. A volume is this, rooted at the
    /// volume's `/`.
    Scope(FsScope, Arc<dyn Backend>),
    /// Several places, and paths as the person typed them.
    Places(PlacesScope, Arc<dyn Backend>, Arc<Claims>),
}

/// The places `fs/claim` has made, for the life of the connector: each a
/// resolved path and what may be done there.
type Claims = Mutex<Vec<(PathBuf, Access)>>;

/// What may be done at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Access {
    reads: bool,
    writes: bool,
}

impl Access {
    /// The access a scope or a call spells, `read` when it spells none, or
    /// the word itself when it is none of the three.
    fn parse(word: Option<&str>) -> Result<Access, &str> {
        let (reads, writes) = match word {
            None | Some(ACCESS_READ) => (true, false),
            Some(ACCESS_WRITE) => (false, true),
            Some(ACCESS_READWRITE) => (true, true),
            Some(other) => return Err(other),
        };
        Ok(Access { reads, writes })
    }

    fn with(self, other: Access) -> Access {
        Access {
            reads: self.reads || other.reads,
            writes: self.writes || other.writes,
        }
    }

    /// Whether everything `asked` is in this.
    fn covers(self, asked: Access) -> bool {
        self.with(asked) == self
    }

    fn of_scope(sc: &FsScope) -> Access {
        Access {
            reads: true,
            writes: sc.writable(),
        }
    }
}

// depth: places, the command line's grant

/// Several places, each with an access of its own, and the words that may
/// become one.
///
/// What a command line grants. A program run as a command is handed paths
/// by the person who typed them, so it names a path as they did: relative
/// to `base`, the directory the command was typed in, or absolute. That is
/// the one difference from [`FsScope`], where the program names files
/// inside a directory it never sees the name of, and it is why this is a
/// second jail and not a list of the first: a path here is checked against
/// every place by where it really is, and there is no inside to be
/// relative to.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacesScope {
    /// Where a relative path starts.
    base: PathBuf,
    /// What is granted outright: a file, or a directory and all under it.
    places: Vec<PlaceSpec>,
    /// The words the person typed for the program. `fs/claim` turns one
    /// into a place, with the access the program asks for, and refuses a
    /// path that is none of them: the program says which of its words are
    /// paths, and cannot say a path nobody typed.
    #[serde(default)]
    typed: Vec<String>,
    /// Cap on a single file, both directions.
    #[serde(default)]
    max_bytes: Option<u64>,
}

/// One granted place, as the scope spells it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceSpec {
    /// Relative to the scope's `base`, or absolute.
    path: String,
    /// [`ACCESS_READ`] (the default), [`ACCESS_WRITE`] or
    /// [`ACCESS_READWRITE`].
    #[serde(default)]
    access: Option<String>,
}

impl PlaceSpec {
    /// Spelled right, or [`PlacesScope::parse`] refused the scope; a place
    /// that somehow is not allows nothing.
    fn access(&self) -> Access {
        Access::parse(self.access.as_deref()).unwrap_or(Access {
            reads: false,
            writes: false,
        })
    }
}

impl PlacesScope {
    fn parse(value: &rmpv::Value) -> Result<Self, String> {
        let parsed: PlacesScope = rmpv::ext::from_value(value.clone())
            .map_err(|e| format!("scope does not parse: {e}"))?;
        if parsed.base.as_os_str().is_empty() {
            return Err("base names no directory".into());
        }
        for place in &parsed.places {
            if place.path.is_empty() {
                return Err("a place names no path".into());
            }
            Access::parse(place.access.as_deref()).map_err(|other| {
                format!(
                    "a place's access must be \"{ACCESS_READ}\", \"{ACCESS_WRITE}\" or \
                     \"{ACCESS_READWRITE}\" (got '{other}' for '{}')",
                    place.path
                )
            })?;
        }
        Ok(parsed)
    }

    fn max_bytes(&self) -> u64 {
        self.max_bytes.unwrap_or(DEFAULT_MAX_BYTES)
    }

    /// Where a path really is, whether or not anything is there yet.
    fn real(&self, fs: &dyn Backend, path: &str) -> Result<PathBuf, String> {
        real_path(fs, &self.base, path)
    }

    /// What the places say about a resolved path: `None` when it is in
    /// none of them, otherwise everything the ones that hold it allow.
    fn access(&self, fs: &dyn Backend, claims: &Claims, real: &Path) -> Option<Access> {
        let granted = self.places.iter().filter_map(|place| {
            let root = self.real(fs, &place.path).ok()?;
            Some((root, place.access()))
        });
        let claimed = claims.lock().unwrap_or_else(|e| e.into_inner()).clone();
        granted
            .chain(claimed)
            .filter(|(root, _)| real.starts_with(root))
            .map(|(_, access)| access)
            .reduce(Access::with)
    }

    /// Whether the person typed `path` for the program: as a word of its
    /// own, or as the value stuck to a flag (`--out=<path>`, `-o<path>`).
    fn typed(&self, path: &str) -> bool {
        self.typed.iter().any(|word| {
            word == path
                || word.strip_suffix(path).is_some_and(|flag| {
                    let short = flag.len() == 2 && flag != "--";
                    flag.starts_with('-') && (flag.ends_with('=') || short)
                })
        })
    }
}

/// What a path outside every place is told. `denied`, and in these words,
/// so a program can say "not granted" where it would have said "not there".
fn ungranted(path: &str) -> CallError {
    CallError::denied(format!("'{path}' is outside what this program was granted"))
}

/// `path` from `base`, with `.` and `..` folded and every part that
/// exists resolved through the filesystem, symlinks included. The part
/// that does not exist yet is kept as written, so a file about to be made
/// has a place to be checked against as much as one that is there.
///
/// Folded before the filesystem is asked, and the answer is what gets
/// opened: the path that was checked and the path that is used are one
/// path, whatever a symlink on the way does with `..`.
fn real_path(fs: &dyn Backend, base: &Path, path: &str) -> Result<PathBuf, String> {
    use std::path::Component;
    if path.is_empty() {
        return Err("the path is empty".into());
    }
    let named = Path::new(path);
    let joined = if names_a_root(named) {
        named.to_path_buf()
    } else {
        base.join(named)
    };
    let mut head = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(head.components().next_back(), Some(Component::Normal(_))) {
                    head.pop();
                } else if !head.has_root() {
                    head.push(part);
                }
            }
            other => head.push(other),
        }
    }
    let mut tail = Vec::new();
    loop {
        if let Ok(mut real) = fs.canonicalize(&head) {
            real.extend(tail.iter().rev());
            return Ok(real);
        }
        if fs.is_symlink(&head) {
            return Err(dangling(path));
        }
        match head.file_name() {
            Some(name) => tail.push(name.to_os_string()),
            None => return Err(format!("'{path}' starts nowhere this filesystem has")),
        }
        head.pop();
    }
}

impl Jail {
    fn fs(&self) -> &dyn Backend {
        match self {
            Jail::Scope(_, fs) | Jail::Places(_, fs, _) => &**fs,
        }
    }

    fn max_bytes(&self) -> u64 {
        match self {
            Jail::Scope(sc, _) => sc.max_bytes(),
            Jail::Places(places, ..) => places.max_bytes(),
        }
    }

    /// What startup refuses by name: a scope directory that will not
    /// resolve, and a place granted only for reading that is not there. A
    /// place that may be written may be a file nobody has made yet.
    fn check(&self) -> Result<(), String> {
        match self {
            Jail::Scope(sc, fs) => sc.root(&**fs).map(|_| ()),
            Jail::Places(places, fs, _) => {
                for place in &places.places {
                    let real = places.real(&**fs, &place.path)?;
                    if !place.access().writes && fs.metadata(&real).is_err() {
                        return Err(format!(
                            "'{}' is granted for reading and is not there",
                            place.path
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    /// The path `call` may touch, or the refusal. `writes` is whether the
    /// call changes what is there, which places judge per path and a scope
    /// judged before it got here; `must_exist` is false for a file a write
    /// may be about to make.
    fn locate(
        &self,
        call: &str,
        path: &str,
        writes: bool,
        must_exist: bool,
    ) -> Result<PathBuf, CallError> {
        match self {
            Jail::Scope(sc, fs) => sc.resolve(&**fs, path, must_exist).map_err(CallError::new),
            Jail::Places(places, fs, claims) => {
                let real = places.real(&**fs, path).map_err(CallError::new)?;
                match places.access(&**fs, claims, &real) {
                    None => Err(ungranted(path)),
                    Some(held) if writes && !held.writes => Err(CallError::denied(format!(
                        "'{path}' was granted for reading, and '{call}' writes"
                    ))),
                    Some(held) if !writes && !held.reads => Err(CallError::denied(format!(
                        "'{path}' was granted for writing, and '{call}' reads"
                    ))),
                    Some(_) => Ok(real),
                }
            }
        }
    }

    /// Whether a resolved path is itself what was granted. A program may
    /// change what is in a place, and not take the place away.
    fn is_granted_root(&self, real: &Path) -> bool {
        match self {
            Jail::Scope(sc, fs) => sc.root(&**fs).is_ok_and(|root| root == real),
            Jail::Places(places, fs, claims) => {
                let claimed = claims.lock().unwrap_or_else(|e| e.into_inner());
                places
                    .places
                    .iter()
                    .filter_map(|place| places.real(&**fs, &place.path).ok())
                    .chain(claimed.iter().map(|(root, _)| root.clone()))
                    .any(|root| root.starts_with(real))
            }
        }
    }

    /// `fs/stat`: what is at a path, in the shape plain diluvium answers
    /// with. `readable` and `writable` say what the grant allows, which
    /// here is the permission that decides.
    fn stat(&self, path: &str) -> CallResult {
        let (real, held) = match self {
            Jail::Scope(sc, fs) => match sc.locate(&**fs, path, false) {
                Ok(real) => (Some(real), Access::of_scope(sc)),
                Err(Refusal::Outside(why)) => return Err(CallError::denied(why)),
                // Inside, and its directory is not there: nothing exists
                // at it and nothing can be made at it.
                Err(Refusal::Unresolved(_)) => (None, Access::of_scope(sc)),
            },
            Jail::Places(places, fs, claims) => {
                let real = places.real(&**fs, path).map_err(CallError::new)?;
                let held = places
                    .access(&**fs, claims, &real)
                    .ok_or_else(|| ungranted(path))?;
                (Some(real), held)
            }
        };
        let fs = self.fs();
        let found = real.as_deref().and_then(|real| fs.metadata(real).ok());
        Ok(rmpv::Value::Map(match found {
            Some(meta) => vec![
                ("exists".into(), true.into()),
                (
                    "kind".into(),
                    if meta.is_dir { "dir" } else { "file" }.into(),
                ),
                ("size".into(), meta.len.into()),
                ("readable".into(), held.reads.into()),
                ("writable".into(), held.writes.into()),
            ],
            None => {
                let makeable = real
                    .as_deref()
                    .and_then(Path::parent)
                    .and_then(|parent| fs.metadata(parent).ok())
                    .is_some_and(|parent| parent.is_dir);
                vec![
                    ("exists".into(), false.into()),
                    ("writable".into(), (held.writes && makeable).into()),
                ]
            }
        }))
    }

    /// `fs/claim`: the program says a word it was handed is a path, and
    /// asks to reach it. A scope answers whether the path is inside it. A
    /// command line's places take the path in as a place of its own when
    /// the person typed it, and refuse it when nobody did.
    fn claim(&self, path: &str, asked: Access) -> CallResult {
        match self {
            Jail::Scope(sc, fs) => {
                match sc.locate(&**fs, path, false) {
                    Err(Refusal::Outside(why)) => return Err(CallError::denied(why)),
                    Ok(_) | Err(Refusal::Unresolved(_)) => {}
                }
                if !Access::of_scope(sc).covers(asked) {
                    return Err(CallError::denied(format!(
                        "'{path}' is in a scope granted for reading"
                    )));
                }
            }
            Jail::Places(places, fs, claims) => {
                let real = places.real(&**fs, path).map_err(CallError::new)?;
                let held = places.access(&**fs, claims, &real);
                if held.is_some_and(|held| held.covers(asked)) {
                    return Ok(true.into());
                }
                if !places.typed(path) {
                    return Err(match held {
                        Some(_) => CallError::denied(format!(
                            "'{path}' was granted for less than this asks"
                        )),
                        None => ungranted(path),
                    });
                }
                claims
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((real, asked));
            }
        }
        Ok(true.into())
    }
}

// depth: a grant's scope, narrower than the wiring

/// What a grant scope says: a place inside the wiring, named the way the
/// program names its paths, and what may be done there. `"in"` or
/// `{scope = "in", access = "readwrite"}`.
///
/// The wiring stays the place the process granted; this only says which
/// part of it one instance may use. So a child sees the same names its
/// parent does, fewer of them, and cannot tell it is not the root.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitSpec {
    scope: String,
    #[serde(default)]
    access: Option<String>,
}

/// A grant scope, resolved through the wiring's jail.
#[derive(Debug, Clone)]
pub struct Limit {
    root: PathBuf,
    access: Access,
}

impl Limit {
    /// The place a grant scope names, and its access. Read when the scope
    /// does not parse.
    fn spec(scope: &Scope) -> Result<(String, Access), String> {
        let spec: LimitSpec = match scope.0.as_str() {
            Some(path) => LimitSpec {
                scope: path.to_string(),
                access: None,
            },
            None => rmpv::ext::from_value(scope.0.clone())
                .map_err(|e| format!("an fs grant scope is \"path\" or {{scope, access?}}: {e}"))?,
        };
        let access = Access::parse(spec.access.as_deref()).map_err(|other| {
            format!(
                "an fs grant's access must be \"{ACCESS_READ}\", \"{ACCESS_WRITE}\" or \
                 \"{ACCESS_READWRITE}\" (got '{other}')"
            )
        })?;
        Ok((spec.scope, access))
    }

    /// Resolve a grant scope inside `jail`. The place must be there, and
    /// the wiring must allow what the scope asks there.
    fn open(jail: &Jail, scope: &Scope) -> Result<Limit, String> {
        let (path, access) = Limit::spec(scope)?;
        let (root, wired) = match jail {
            Jail::Scope(sc, fs) => (
                sc.locate(&**fs, &path, true).map_err(Refusal::sentence)?,
                Access::of_scope(sc),
            ),
            Jail::Places(places, fs, claims) => {
                let real = places.real(&**fs, &path)?;
                if fs.metadata(&real).is_err() {
                    return Err(format!("'{path}' is not there"));
                }
                let wired = places
                    .access(&**fs, claims, &real)
                    .ok_or_else(|| format!("'{path}' is outside what this program was granted"))?;
                (real, wired)
            }
        };
        if !wired.covers(access) {
            return Err(format!("'{path}' is granted for less than this scope asks"));
        }
        Ok(Limit { root, access })
    }

    /// What every limit holding `real` allows together, or `None` when no
    /// limit holds it.
    fn access(limits: &[Limit], real: &Path) -> Option<Access> {
        limits
            .iter()
            .filter(|l| real.starts_with(&l.root))
            .map(|l| l.access)
            .reduce(Access::with)
    }
}

/// A path outside every grant scope the calling instance holds. `denied`,
/// as one outside the wiring is: nobody looked.
fn unscoped_path(path: &str) -> CallError {
    CallError::denied(format!("'{path}' is outside this instance's fs grant"))
}

/// A jail and, for an instance whose grants narrow it, the limits it is
/// held to. `None` is the whole wiring.
struct Bounded {
    jail: Jail,
    limits: Option<Vec<Limit>>,
}

impl Bounded {
    fn fs(&self) -> &dyn Backend {
        self.jail.fs()
    }

    fn max_bytes(&self) -> u64 {
        self.jail.max_bytes()
    }

    fn locate(
        &self,
        call: &str,
        path: &str,
        writes: bool,
        must_exist: bool,
    ) -> Result<PathBuf, CallError> {
        let real = self.jail.locate(call, path, writes, must_exist)?;
        let Some(limits) = &self.limits else {
            return Ok(real);
        };
        match Limit::access(limits, &real) {
            None => Err(unscoped_path(path)),
            Some(held) if writes && !held.writes => Err(CallError::denied(format!(
                "'{path}' is in this instance's fs grant for reading, and '{call}' writes"
            ))),
            Some(held) if !writes && !held.reads => Err(CallError::denied(format!(
                "'{path}' is in this instance's fs grant for writing, and '{call}' reads"
            ))),
            Some(_) => Ok(real),
        }
    }

    /// A program may not move what it was granted, or anything holding it.
    fn is_granted_root(&self, real: &Path) -> bool {
        self.jail.is_granted_root(real)
            || self
                .limits
                .iter()
                .flatten()
                .any(|l| l.root.starts_with(real))
    }

    /// Where a path is, for `fs/stat` and `fs/claim`: `None` when it is
    /// inside the wiring and its directory is not there.
    fn real(&self, path: &str) -> Result<Option<PathBuf>, CallError> {
        match &self.jail {
            Jail::Scope(sc, fs) => match sc.locate(&**fs, path, false) {
                Ok(real) => Ok(Some(real)),
                Err(Refusal::Outside(why)) => Err(CallError::denied(why)),
                Err(Refusal::Unresolved(_)) => Ok(None),
            },
            Jail::Places(places, fs, _) => {
                places.real(&**fs, path).map(Some).map_err(CallError::new)
            }
        }
    }

    /// What the limits allow at `path`, refusing one outside them all.
    fn held(&self, limits: &[Limit], path: &str) -> Result<Access, CallError> {
        self.real(path)?
            .and_then(|real| Limit::access(limits, &real))
            .ok_or_else(|| unscoped_path(path))
    }

    fn stat(&self, path: &str) -> CallResult {
        let Some(limits) = &self.limits else {
            return self.jail.stat(path);
        };
        let held = self.held(limits, path)?;
        let rmpv::Value::Map(entries) = self.jail.stat(path)? else {
            unreachable!("Jail::stat answers a map");
        };
        Ok(rmpv::Value::Map(
            entries
                .into_iter()
                .map(|(k, v)| {
                    let narrowed = match k.as_str() {
                        Some("readable") => Some(held.reads),
                        Some("writable") => Some(held.writes),
                        _ => None,
                    };
                    match narrowed {
                        Some(allowed) => (k, (v.as_bool() == Some(true) && allowed).into()),
                        None => (k, v),
                    }
                })
                .collect(),
        ))
    }

    fn claim(&self, path: &str, asked: Access) -> CallResult {
        if let Some(limits) = &self.limits {
            if !self.held(limits, path)?.covers(asked) {
                return Err(CallError::denied(format!(
                    "'{path}' is in this instance's fs grant for less than this asks"
                )));
            }
        }
        self.jail.claim(path, asked)
    }
}

// depth: a volume scope

/// An aloelite volume, as a scope names it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeScope {
    volume_file: PathBuf,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    mount_point: Option<String>,
    #[serde(default)]
    access: Option<String>,
    #[serde(default)]
    max_bytes: Option<u64>,
}

impl Grant {
    /// A map naming `volume_file` is a volume and one naming `places` is
    /// places; anything else is a directory.
    pub fn parse(scope: Option<&Scope>) -> Result<Grant, String> {
        let names = |key: &str| {
            scope
                .and_then(|Scope(v)| v.as_map())
                .is_some_and(|m| m.iter().any(|(k, _)| k.as_str() == Some(key)))
        };
        if let (true, Some(Scope(value))) = (names("places"), scope) {
            return PlacesScope::parse(value).map(Grant::Places);
        }
        if !names("volume_file") {
            return FsScope::parse(scope).map(Grant::Dir);
        }
        let Some(Scope(value)) = scope else {
            unreachable!("a volume scope was found in it");
        };
        let parsed: VolumeScope = rmpv::ext::from_value(value.clone())
            .map_err(|e| format!("scope does not parse: {e}"))?;
        if parsed.volume_file.as_os_str().is_empty() {
            return Err("volume_file names no file".into());
        }
        // The same two spellings, checked by the directory scope's parser.
        FsScope::parse(Some(&Scope(rmpv::Value::Map(vec![
            ("scope".into(), "/".into()),
            (
                "access".into(),
                parsed
                    .access
                    .clone()
                    .unwrap_or_else(|| "read".into())
                    .into(),
            ),
        ]))))?;
        Ok(Grant::Volume(parsed))
    }

    /// The jail and the filesystem it runs over. A volume is opened once
    /// per connector and kept, so its mount is held for the connector's
    /// life rather than made per call; `claims` are kept the same way.
    fn open(
        self,
        host: &Arc<dyn Backend>,
        volumes: &Volumes,
        claims: &Arc<Claims>,
    ) -> Result<Jail, String> {
        match self {
            Grant::Dir(sc) => Ok(Jail::Scope(sc, host.clone())),
            Grant::Places(places) => Ok(Jail::Places(places, host.clone(), claims.clone())),
            Grant::Volume(v) => {
                let jail = FsScope {
                    scope: PathBuf::from("/"),
                    access: v.access.clone(),
                    max_bytes: v.max_bytes,
                };
                Ok(Jail::Scope(jail, volumes.get(&v)?))
            }
        }
    }
}

/// Everything that names a mount: the file, the volume, the mount point,
/// and whether it is read-write.
type MountKey = (PathBuf, String, String, bool);

/// The volumes a connector has open, by [`MountKey`].
#[derive(Default)]
struct Volumes {
    #[cfg(feature = "aloelite")]
    open: std::sync::Mutex<std::collections::HashMap<MountKey, Arc<dyn Backend>>>,
}

impl VolumeScope {
    fn key(&self) -> MountKey {
        (
            self.volume_file.clone(),
            self.volume
                .clone()
                .unwrap_or_else(|| DEFAULT_VOLUME.to_string()),
            self.mount_point.clone().unwrap_or_else(|| "/".to_string()),
            self.access.as_deref() == Some("readwrite"),
        )
    }
}

impl Volumes {
    #[cfg(feature = "aloelite")]
    fn get(&self, v: &VolumeScope) -> Result<Arc<dyn Backend>, String> {
        let key = v.key();
        let writable = key.3;
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(fs) = open.get(&key) {
            return Ok(fs.clone());
        }
        let fs: Arc<dyn Backend> = Arc::new(drt_platform::aloelite::AloeliteFs::open(
            &key.0, &key.1, &key.2, writable,
        )?);
        open.insert(key, fs.clone());
        Ok(fs)
    }

    #[cfg(not(feature = "aloelite"))]
    fn get(&self, v: &VolumeScope) -> Result<Arc<dyn Backend>, String> {
        let (file, volume, _, _) = v.key();
        Err(format!(
            "volume_file {} names aloelite volume '{volume}', and this build carries no \
             aloelite (the full and wasi profiles do)",
            file.display()
        ))
    }
}

#[derive(Debug, Deserialize)]
struct PathArgs {
    path: String,
}

#[derive(Debug, Deserialize)]
struct MoveArgs {
    from: String,
    /// The new path in full, the name included.
    to: String,
}

#[derive(Debug, Deserialize)]
struct ClaimArgs {
    path: String,
    /// [`ACCESS_READ`] (the default), [`ACCESS_WRITE`] or
    /// [`ACCESS_READWRITE`].
    #[serde(default)]
    access: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WriteArgs {
    path: String,
    /// Bytes to write. A Lua string arrives as msgpack str or bin; both are
    /// the same byte sequence, and neither is required to be UTF-8.
    #[serde(default)]
    data: Option<rmpv::Value>,
    #[serde(default)]
    append: bool,
}

fn bytes_of(value: &rmpv::Value) -> Option<Vec<u8>> {
    match value {
        rmpv::Value::String(s) => Some(s.as_bytes().to_vec()),
        rmpv::Value::Binary(b) => Some(b.clone()),
        _ => None,
    }
}

pub struct FsConnector {
    fs: Arc<dyn Backend>,
    volumes: Arc<Volumes>,
    claims: Arc<Claims>,
}

impl FsConnector {
    /// Over the process's filesystem (`drt_platform::fs::host`): the disk
    /// natively and under wasmtime, the page's memory filesystem in a
    /// browser.
    pub fn new() -> Self {
        FsConnector {
            fs: drt_platform::fs::host(),
            volumes: Arc::default(),
            claims: Arc::default(),
        }
    }

    /// Over a backend of the caller's choosing -- a test's, or a page's.
    pub fn with_backend(fs: Arc<dyn Backend>) -> Self {
        FsConnector {
            fs,
            volumes: Arc::default(),
            claims: Arc::default(),
        }
    }
}

impl Default for FsConnector {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Connector for FsConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(GrantScopeType {
            fs: self.fs.clone(),
            volumes: self.volumes.clone(),
        })
    }

    /// A child's scope fits when it resolves inside the wiring to a place
    /// under its parent's, asking no more access there. A parent grant
    /// with no scope holds the whole wiring.
    fn narrows(
        &self,
        _capability: &str,
        wiring: Option<&Scope>,
        parent: Option<&Scope>,
        child: &Scope,
    ) -> Result<(), String> {
        let jail = self.jail(wiring)?;
        let inner = Limit::open(&jail, child)?;
        let Some(parent) = parent else {
            return Ok(());
        };
        let outer = Limit::open(&jail, parent)?;
        if !inner.root.starts_with(&outer.root) {
            return Err(format!(
                "'{}' is not inside '{}', the parent's",
                Limit::spec(child)?.0,
                Limit::spec(parent)?.0
            ));
        }
        if !outer.access.covers(inner.access) {
            return Err(format!(
                "'{}' asks more access than the parent's grant there",
                Limit::spec(child)?.0
            ));
        }
        Ok(())
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        self.answer(call, args, scope, None)
    }

    /// Held to the caller's grant scopes, unless some grant that lets the
    /// call through carries none: that one holds the whole wiring.
    async fn call_as(
        &self,
        asker: &Asker<'_>,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        let grants = (!asker.unscoped && !asker.grants.is_empty()).then_some(asker.grants);
        self.answer(call, args, scope, grants)
    }
}

impl FsConnector {
    fn jail(&self, scope: Option<&Scope>) -> Result<Jail, String> {
        Grant::parse(scope).and_then(|g| g.open(&self.fs, &self.volumes, &self.claims))
    }

    fn answer(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
        grants: Option<&[Scope]>,
    ) -> CallResult {
        let jail = self.jail(scope).map_err(CallError::new)?;
        let limits = match grants {
            None => None,
            Some(grants) => Some(
                grants
                    .iter()
                    .map(|g| Limit::open(&jail, g))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        CallError::denied(format!("{call}: this instance's fs grant: {e}"))
                    })?,
            ),
        };
        let jail = Bounded { jail, limits };
        let fs = jail.fs();
        let need_args = |what: &str| -> Result<rmpv::Value, CallError> {
            args.clone()
                .ok_or_else(|| CallError::new(format!("{call} takes args {what}")))
        };
        // A read-only scope refuses a writing call for what it is, before
        // it reads what the call names. Places decide per path, in `locate`.
        if let (Jail::Scope(sc, _), "fs/write" | "fs/remove" | "fs/move" | "fs/mkdir") =
            (&jail.jail, call)
        {
            if !sc.writable() {
                return Err(CallError::new(format!(
                    "'{call}' needs access = \"{ACCESS_READWRITE}\"; this scope is read-only"
                )));
            }
        }

        match call {
            "fs/read" => {
                let a: PathArgs = rmpv::ext::from_value(need_args("{path}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let path = jail.locate(call, &a.path, false, true)?;
                let meta = fs
                    .metadata(&path)
                    .map_err(|e| CallError::new(format!("'{}': {e}", a.path)))?;
                if meta.len > jail.max_bytes() {
                    return Err(CallError::new(format!(
                        "'{}' is {} bytes, past the {}-byte cap this scope allows",
                        a.path,
                        meta.len,
                        jail.max_bytes()
                    )));
                }
                let bytes = fs
                    .read(&path)
                    .map_err(|e| CallError::new(format!("'{}': {e}", a.path)))?;
                // msgpack bin and str decode identically in the guest, and
                // bin is byte-exact where a str would force UTF-8.
                Ok(rmpv::Value::Binary(bytes))
            }
            "fs/write" => {
                let a: WriteArgs = rmpv::ext::from_value(need_args("{path, data, append?}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let data = a
                    .data
                    .as_ref()
                    .and_then(bytes_of)
                    .ok_or_else(|| CallError::new("fs/write needs data (a string)"))?;
                let path = jail.locate(call, &a.path, true, false)?;
                let existing = if a.append {
                    fs.metadata(&path).map(|m| m.len).unwrap_or(0)
                } else {
                    0
                };
                if existing + data.len() as u64 > jail.max_bytes() {
                    return Err(CallError::new(format!(
                        "writing '{}' would reach {} bytes, past the {}-byte cap this scope \
                         allows",
                        a.path,
                        existing + data.len() as u64,
                        jail.max_bytes()
                    )));
                }
                fs.write(&path, &data, a.append)
                    .map_err(|e| CallError::new(format!("'{}': {e}", a.path)))?;
                Ok(rmpv::Value::Nil)
            }
            "fs/list" => {
                let rel = match args.as_ref().and_then(|v| {
                    v.as_map()
                        .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some("path")))
                        .and_then(|(_, v)| v.as_str())
                }) {
                    Some(p) => p.to_string(),
                    None => ".".to_string(),
                };
                let dir = jail.locate(call, &rel, false, true)?;
                let names = fs
                    .read_dir(&dir)
                    .map_err(|e| CallError::new(format!("'{rel}': {e}")))?;
                Ok(rmpv::Value::Array(
                    names.into_iter().map(rmpv::Value::from).collect(),
                ))
            }
            "fs/remove" => {
                let a: PathArgs = rmpv::ext::from_value(need_args("{path}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let path = jail.locate(call, &a.path, true, true)?;
                fs.remove_file(&path)
                    .map_err(|e| CallError::new(format!("'{}': {e}", a.path)))?;
                Ok(rmpv::Value::Nil)
            }
            // A move never replaces anything, so holding `fs/move` and not
            // `fs/write` or `fs/remove` cannot lose a file.
            "fs/move" => {
                let a: MoveArgs = rmpv::ext::from_value(need_args("{from, to}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let from = jail.locate(call, &a.from, true, true)?;
                let to = jail.locate(call, &a.to, true, false)?;
                if jail.is_granted_root(&from) {
                    return Err(CallError::denied(format!(
                        "'{}' is what was granted, and it stays where it is",
                        a.from
                    )));
                }
                if to != from && to.starts_with(&from) {
                    return Err(CallError::new(format!(
                        "'{}' is inside '{}', and a directory does not go into itself",
                        a.to, a.from
                    )));
                }
                fs.rename(&from, &to).map_err(|e| {
                    CallError::new(match e.kind() {
                        std::io::ErrorKind::AlreadyExists => {
                            format!("'{}' is already there, and a move replaces nothing", a.to)
                        }
                        _ => format!("'{}' to '{}': {e}", a.from, a.to),
                    })
                })?;
                Ok(rmpv::Value::Nil)
            }
            // One directory, in one that is there. Answers whether it made
            // it: `false` when there already was one.
            "fs/mkdir" => {
                let a: PathArgs = rmpv::ext::from_value(need_args("{path}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let path = jail.locate(call, &a.path, true, false)?;
                if let Ok(there) = fs.metadata(&path) {
                    return if there.is_dir {
                        Ok(false.into())
                    } else {
                        Err(CallError::new(format!("'{}' is a file", a.path)))
                    };
                }
                if !path
                    .parent()
                    .is_some_and(|parent| fs.metadata(parent).is_ok_and(|m| m.is_dir))
                {
                    return Err(CallError::new(format!(
                        "'{}': make the directory it goes in first",
                        a.path
                    )));
                }
                fs.create_dir_all(&path)
                    .map_err(|e| CallError::new(format!("'{}': {e}", a.path)))?;
                Ok(true.into())
            }
            "fs/stat" => {
                let a: PathArgs = rmpv::ext::from_value(need_args("{path}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                jail.stat(&a.path)
            }
            "fs/claim" => {
                let a: ClaimArgs = rmpv::ext::from_value(need_args("{path, access?}")?)
                    .map_err(|e| CallError::new(format!("{call} args: {e}")))?;
                let asked = Access::parse(a.access.as_deref()).map_err(|other| {
                    CallError::new(format!(
                        "fs/claim: access is \"{ACCESS_READ}\", \"{ACCESS_WRITE}\" or \
                         \"{ACCESS_READWRITE}\" (got '{other}')"
                    ))
                })?;
                jail.claim(&a.path, asked)
            }
            other => Err(CallError::new(format!(
                "the fs connector answers 'fs/read', 'fs/write', 'fs/list', 'fs/remove', \
                 'fs/move', 'fs/mkdir', 'fs/stat' and 'fs/claim'; '{other}' is none of them"
            ))),
        }
    }
}
