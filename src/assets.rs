//! The asset shelf: agents publish a file by writing it into `.aeon/assets/`. That is a link to
//! a directory in Aeon's home, so evidence outlives the worktree it was made in.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::new_file::{open_beneath, open_worktree};
use crate::redact::Redactor;
use crate::store::Store;

/// Where an agent finds its shelf, below its working directory.
pub const LINK: &str = ".aeon/assets";
/// Keeps the link out of commits without touching the repository's own ignore rules.
const IGNORE_FILE: &str = ".aeon/.gitignore";
const SHELF_IGNORE: &str = "# Aeon asset shelf\n/assets\n/.gitignore\n";
/// `shot.png.meta.json` describes `shot.png`.
const SIDECAR: &str = ".meta.json";
const SIDECAR_BYTES: u64 = 16 * 1024;
/// A file changed this recently may still be growing: it is announced, not yet shown.
const SETTLE_MS: i64 = 700;
const MAX_FILES: usize = 1000;
/// Bounds one look at a shelf, at about a microsecond a file.
const MAX_LOOKED_AT: usize = 20_000;
const MAX_DEPTH: usize = 6;
const MAX_SHELVES: usize = 50;
/// Git's own window for telling text from binary.
const PROBE_BYTES: u64 = 8000;
const EXCERPT_CHARS: usize = 900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    Orchestrator,
    Item(i64),
}

impl Owner {
    pub(crate) fn parse(name: &str) -> Option<Owner> {
        if name == "orchestrator" {
            return Some(Owner::Orchestrator);
        }
        let id = name.parse::<i64>().ok().filter(|id| *id > 0 && id.to_string() == name)?;
        Some(Owner::Item(id))
    }

    fn name(self) -> String {
        match self {
            Owner::Orchestrator => "orchestrator".into(),
            Owner::Item(id) => id.to_string(),
        }
    }

    pub(crate) fn item_id(self) -> Option<i64> {
        match self {
            Owner::Orchestrator => None,
            Owner::Item(id) => Some(id),
        }
    }
}

/// Where the shelves are: agents see their own through `.aeon/assets` as `<dir>/<owner>`.
pub(crate) fn shelves_dir(home: &Path) -> PathBuf {
    home.join("assets")
}

fn shelf_dir(home: &Path, owner: Owner) -> PathBuf {
    shelves_dir(home).join(owner.name())
}

/// Opens a published file. `None` for anything but a listed regular file inside the shelf.
pub(crate) fn open(home: &Path, owner: Owner, path: &str) -> io::Result<Option<File>> {
    open_below(&shelf_dir(home, owner), path)
}

/// Puts a file of Aeon's own making on a shelf. It is there whole or not at all, and one that
/// is there already stays as it is: `path` names its content.
pub(crate) fn publish(
    home: &Path,
    owner: Owner,
    path: &str,
    content: &[u8],
    title: Option<&str>,
) -> Result<()> {
    let (below, name) = path.rsplit_once('/').context("it goes into a directory of its own")?;
    let dir = shelf_dir(home, owner).join(below);
    fs::create_dir_all(&dir)?;
    // An agent can have put a link there, to where nothing of ours belongs.
    ensure!(fs::symlink_metadata(&dir)?.is_dir(), "{below} is not a directory");
    let place = |name: &str, content: &[u8]| -> io::Result<()> {
        let temp = dir.join(format!(".{name}.next"));
        match fs::remove_file(&temp) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        io::Write::write_all(&mut File::create_new(&temp)?, content)?;
        fs::rename(&temp, dir.join(name))
    };
    if let Some(title) = title {
        let sidecar = serde_json::json!({ "title": title }).to_string();
        place(&format!("{name}{SIDECAR}"), sidecar.as_bytes())?;
    }
    if !fs::symlink_metadata(dir.join(name)).is_ok_and(|found| found.is_file()) {
        place(name, content)?;
    }
    Ok(())
}

/// Takes the files of `dir` that `old` picks off a shelf, with their sidecars.
pub(crate) fn unpublish(
    home: &Path,
    owner: Owner,
    dir: &str,
    old: impl Fn(&str) -> bool,
) -> Result<()> {
    let real = shelf_dir(home, owner).join(dir);
    match fs::symlink_metadata(&real) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        found => ensure!(found?.is_dir(), "{dir} is not a directory"),
    }
    for entry in fs::read_dir(&real)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        if old(&format!("{dir}/{}", name.strip_suffix(SIDECAR).unwrap_or(&name))) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Opens a regular file below `dir` that is not hidden, following no link.
pub(crate) fn open_below(dir: &Path, path: &str) -> io::Result<Option<File>> {
    let hidden = path.split('/').any(|part| part.is_empty() || part.starts_with('.'));
    if hidden || path.contains('\0') {
        return Ok(None);
    }
    let Some(root) = open_worktree(dir)? else { return Ok(None) };
    let file = match open_beneath(&root, Path::new(path), libc::O_NONBLOCK) {
        Ok(file) => file,
        Err(err) => {
            return match err.raw_os_error() {
                Some(
                    libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::ENAMETOOLONG | libc::ENXIO,
                ) => Ok(None),
                _ => Err(err),
            };
        }
    };
    Ok(file.metadata()?.is_file().then_some(file))
}

/// Gives the agent working in `dir` its shelf. Safe to repeat.
pub(crate) fn attach(home: &Path, owner: Owner, dir: &Path) -> Result<()> {
    let shelf = shelf_dir(home, owner);
    fs::create_dir_all(&shelf).with_context(|| format!("could not create {}", shelf.display()))?;
    let link = dir.join(LINK);
    let parent = link.parent().expect("the link has a parent");
    match fs::create_dir(parent) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => {
            return Err(err).with_context(|| format!("could not create {}", parent.display()));
        }
        _ => {}
    }
    // A link here would put the shelf, and what cleanup removes, somewhere else.
    let real = fs::symlink_metadata(parent)?.is_dir();
    ensure!(real, "{} is not a directory", parent.display());
    assert!(shelf.is_absolute(), "the shelf link needs an absolute target");
    if let Some(target) = link_target(&link)? {
        ensure!(target == shelf, "{} already exists and is not Aeon's", link.display());
        return Ok(());
    }
    let ignore = dir.join(IGNORE_FILE);
    if own_ignore(&ignore)? {
        return std::os::unix::fs::symlink(&shelf, &link)
            .with_context(|| format!("could not link {}", link.display()));
    }
    let mut file = File::create_new(&ignore).with_context(|| {
        format!("could not create the shelf ignore file at {}", ignore.display())
    })?;
    let setup = io::Write::write_all(&mut file, SHELF_IGNORE.as_bytes())
        .and_then(|()| std::os::unix::fs::symlink(&shelf, &link));
    if let Err(err) = setup {
        fs::remove_file(&ignore).with_context(|| {
            format!("shelf setup failed ({err}); could not remove {}", ignore.display())
        })?;
        return Err(err).with_context(|| format!("could not set up {}", link.display()));
    }
    Ok(())
}

fn link_target(link: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read_link(link) {
        Ok(target) => Ok(Some(target)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub(crate) fn is_attached(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(LINK)).is_ok()
}

/// Removes the link for this owner. Published files and repository files stay where they are.
pub(crate) fn detach(home: &Path, owner: Owner, dir: &Path) -> Result<()> {
    let link = dir.join(LINK);
    let parent = link.parent().expect("the link has a parent");
    let shelf = shelf_dir(home, owner);
    assert!(shelf.is_absolute(), "the shelf link must have an absolute target");
    let info = match fs::symlink_metadata(parent) {
        Ok(info) => info,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(err).with_context(|| format!("could not inspect {}", parent.display()));
        }
    };
    if !info.is_dir() || !is_shelf_link(&link, &shelf)? {
        return Ok(());
    }
    let ignore = dir.join(IGNORE_FILE);
    if own_ignore(&ignore)? {
        fs::remove_file(&ignore)?;
    }
    fs::remove_file(&link).with_context(|| format!("could not unlink {}", link.display()))?;
    match fs::remove_dir(parent) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(err) => Err(err).with_context(|| format!("could not remove {}", parent.display())),
    }
}

fn is_shelf_link(link: &Path, shelf: &Path) -> io::Result<bool> {
    match link_target(link) {
        Ok(target) => Ok(target.as_deref() == Some(shelf)),
        Err(err) if err.kind() == io::ErrorKind::InvalidInput => Ok(false),
        Err(err) => Err(err),
    }
}

fn own_ignore(path: &Path) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    let expected = SHELF_IGNORE.as_bytes();
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return Ok(false);
    }
    Ok(fs::read(path)? == expected)
}

/// One look at a shelf's directory. Comparing two tells whether anything changed.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Scan {
    files: Vec<Found>,
    truncated: bool,
    scan_incomplete: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Found {
    path: String,
    state: FileState,
    /// Unlike the time of modification, this moves when an old file is copied or moved here.
    /// The latest there is for what is being written or could not be read.
    arrived_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
enum FileState {
    /// Without a size, so that a growing file is one change and not one per look.
    Writing,
    Ready {
        size: u64,
        modified_ms: i64,
    },
    Unservable(String),
}

impl Scan {
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.scan_incomplete
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.files.iter().all(|file| file.state != FileState::Writing)
    }
}

pub(crate) fn scan(home: &Path, owner: Owner) -> Result<Scan> {
    let mut scan = Scan::default();
    let mut remaining = MAX_LOOKED_AT;
    walk(&shelf_dir(home, owner), "", 1, now_ms()?, &mut scan, &mut remaining);
    scan.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(keep_newest(scan))
}

/// Lists what is below `dir`. A directory that cannot be read is listed itself, with the reason:
/// it must neither hide the files around it nor go unnoticed.
fn walk(dir: &Path, prefix: &str, depth: usize, now: i64, scan: &mut Scan, remaining: &mut usize) {
    let Err(err) = list(dir, prefix, depth, now, scan, remaining) else { return };
    if err.kind() == io::ErrorKind::NotFound {
        return;
    }
    // The shelf itself goes by the name agents know. Dot names are never listed, so it is free.
    let path = if prefix.is_empty() { LINK } else { prefix.trim_end_matches('/') };
    let why = format!("this directory could not be read: {err}");
    let state = FileState::Unservable(why);
    scan.files.push(Found { path: path.into(), state, arrived_ms: i64::MAX });
}

fn list(
    dir: &Path,
    prefix: &str,
    depth: usize,
    now: i64,
    scan: &mut Scan,
    remaining: &mut usize,
) -> io::Result<()> {
    assert!((1..=MAX_DEPTH).contains(&depth));
    assert!(*remaining <= MAX_LOOKED_AT);
    for entry in fs::read_dir(dir)? {
        if *remaining == 0 {
            scan.scan_incomplete = true;
            return Ok(());
        }
        *remaining -= 1;
        let entry = entry?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let path = format!("{prefix}{}", name.to_string_lossy());
        let kind = entry.file_type()?;
        if kind.is_dir() && depth < MAX_DEPTH {
            walk(&entry.path(), &format!("{path}/"), depth + 1, now, scan, remaining);
            continue;
        }
        let found = match entry.metadata() {
            Ok(found) => found,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let unservable = |why: &str| FileState::Unservable(why.into());
        let state = if name.to_str().is_none() {
            unservable("the name is not UTF-8")
        } else if kind.is_symlink() {
            unservable("links are not followed, copy the file instead")
        } else if kind.is_dir() {
            unservable("this directory is nested too deep")
        } else if !kind.is_file() {
            unservable("not a regular file")
        } else {
            file_state(&found, now)?
        };
        let arrived_ms = match state {
            FileState::Writing => i64::MAX,
            _ => found.ctime() * 1000 + found.ctime_nsec() / 1_000_000,
        };
        scan.files.push(Found { path, state, arrived_ms });
    }
    Ok(())
}

/// Cuts a long shelf to its newest files. A sidecar comes with its file, and is not counted.
fn keep_newest(scan: Scan) -> Scan {
    let subject = |file: &Found| find(&scan, file.path.strip_suffix(SIDECAR)?);
    let mut newest: Vec<&Found> =
        scan.files.iter().filter(|file| subject(file).is_none()).collect();
    if newest.len() <= MAX_FILES {
        return scan;
    }
    newest.sort_by_key(|file| Reverse(file.arrived_ms));
    let kept: HashSet<&str> = newest[..MAX_FILES].iter().map(|file| file.path.as_str()).collect();
    let keep = |file: &&Found| kept.contains(subject(file).unwrap_or(file).path.as_str());
    Scan { files: scan.files.iter().filter(keep).cloned().collect(), truncated: true, ..scan }
}

fn file_state(found: &fs::Metadata, now: i64) -> io::Result<FileState> {
    let modified_ms = epoch_ms(found.modified()?);
    let writing = (0..SETTLE_MS).contains(&(now - modified_ms));
    Ok(if writing {
        FileState::Writing
    } else {
        FileState::Ready { size: found.len(), modified_ms }
    })
}

fn now_ms() -> Result<i64> {
    let now = epoch_ms(SystemTime::now());
    ensure!(now > 0, "the clock is before 1970");
    Ok(now)
}

/// A copied file can carry any time, also one before 1970.
fn epoch_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// Changes with the file's content: a URL carrying it can be cached for good.
pub(crate) fn version(found: &fs::Metadata) -> io::Result<String> {
    Ok(version_text(epoch_ms(found.modified()?), found.len()))
}

fn version_text(modified_ms: i64, size: u64) -> String {
    format!("{modified_ms:x}-{size:x}")
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Video,
    Pdf,
    Html,
    Markdown,
    Json,
    Diff,
    Text,
    File,
}

impl Kind {
    /// By extension. `None` is for the caller to settle from the content.
    pub(crate) fn of_name(path: &str) -> Option<Kind> {
        Some(match extension(path).as_str() {
            "png" | "apng" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "svg" => Kind::Image,
            "mp4" | "m4v" | "webm" | "mov" | "ogv" => Kind::Video,
            "pdf" => Kind::Pdf,
            "html" | "htm" => Kind::Html,
            "md" | "markdown" => Kind::Markdown,
            "json" => Kind::Json,
            "diff" | "patch" => Kind::Diff,
            _ => return None,
        })
    }

    pub(crate) fn of_content(head: &[u8]) -> Kind {
        // A character can be cut in two at the end of the window.
        let text = match std::str::from_utf8(head) {
            Ok(_) => true,
            Err(err) => err.error_len().is_none(),
        };
        if text && !head.contains(&0) { Kind::Text } else { Kind::File }
    }

    /// Seen at a glance, without being opened.
    pub(crate) fn is_visual(self) -> bool {
        matches!(self, Kind::Image | Kind::Video)
    }

    fn has_excerpt(self) -> bool {
        matches!(self, Kind::Markdown | Kind::Json | Kind::Diff | Kind::Text)
    }
}

pub(crate) fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default()
}

/// The start of a file, as much as telling text from binary needs.
pub(crate) fn read_head(file: &mut File) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    file.take(PROBE_BYTES).read_to_end(&mut head)?;
    Ok(head)
}

#[derive(Debug, Serialize)]
pub struct Asset {
    /// Stays the same when the file is rewritten; `src` changes then.
    pub id: String,
    pub path: String,
    pub kind: Kind,
    /// Below the asset origin. Null while the file cannot be shown.
    pub src: Option<String>,
    pub size: Option<u64>,
    pub modified_at: Option<i64>,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub order: Option<f64>,
    pub excerpt: Option<String>,
    /// The file is still being written.
    pub writing: bool,
    /// What the agent should know went wrong, for example an unreadable sidecar.
    pub problem: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Shelf {
    /// Null for the orchestrator's own shelf.
    pub item_id: Option<i64>,
    pub title: Option<String>,
    pub repo: Option<String>,
    pub assets: Vec<Asset>,
    /// Either the file count or the scan limit was reached.
    pub truncated: bool,
    /// The newest file may be among the entries we did not visit.
    pub scan_incomplete: bool,
}

#[derive(Debug, Default, Deserialize)]
struct Sidecar {
    title: Option<String>,
    caption: Option<String>,
    order: Option<f64>,
}

/// Reads what the panel shows of each scanned file: its kind, its sidecar and an excerpt.
pub(crate) fn describe(home: &Path, store: &Store, owner: Owner, scan: &Scan) -> Result<Shelf> {
    let item = match owner.item_id() {
        Some(id) => store.find_item(id)?,
        None => None,
    };
    let (title, repo) = item.map(|item| (item.title, item.repo)).unzip();
    let mut listed = Vec::with_capacity(scan.files.len());
    for file in &scan.files {
        let subject = file.path.strip_suffix(SIDECAR);
        if subject.is_some_and(|path| find(scan, path).is_some()) {
            continue;
        }
        let modified = match file.state {
            FileState::Ready { modified_ms, .. } => modified_ms,
            _ => i64::MAX,
        };
        let mut asset = describe_file(home, owner, file, &store.redactor)?;
        if subject.is_some() && asset.problem.is_none() {
            asset.problem = Some("no file beside it has this name without .meta.json".into());
        }
        read_sidecar(home, owner, scan, &mut asset, &store.redactor);
        listed.push((modified, asset));
    }
    let order = |asset: &Asset| asset.order.unwrap_or(f64::INFINITY);
    listed.sort_by(|(a_time, a), (b_time, b)| {
        let placed = order(a).total_cmp(&order(b));
        placed.then(b_time.cmp(a_time)).then_with(|| a.path.cmp(&b.path))
    });
    let assets = listed.into_iter().map(|(_, asset)| asset).collect();
    Ok(Shelf {
        item_id: owner.item_id(),
        title,
        repo,
        assets,
        truncated: scan.truncated || scan.scan_incomplete,
        scan_incomplete: scan.scan_incomplete,
    })
}

fn find<'a>(scan: &'a Scan, path: &str) -> Option<&'a Found> {
    let at = scan.files.binary_search_by(|file| file.path.as_str().cmp(path)).ok()?;
    Some(&scan.files[at])
}

fn describe_file(home: &Path, owner: Owner, file: &Found, redactor: &Redactor) -> Result<Asset> {
    let id = format!("{}/{}", owner.name(), file.path);
    let mut asset = Asset {
        kind: Kind::of_name(&file.path).unwrap_or(Kind::File),
        path: file.path.clone(),
        src: None,
        size: None,
        modified_at: None,
        title: None,
        caption: None,
        order: None,
        excerpt: None,
        writing: file.state == FileState::Writing,
        problem: None,
        id,
    };
    let (size, modified_ms) = match &file.state {
        FileState::Ready { size, modified_ms } => (*size, *modified_ms),
        FileState::Writing => return Ok(asset),
        FileState::Unservable(why) => {
            asset.problem = Some(why.clone());
            return Ok(asset);
        }
    };
    asset.size = Some(size);
    asset.modified_at = Some(modified_ms.div_euclid(1000));
    let known = Kind::of_name(&file.path);
    if known.is_none_or(Kind::has_excerpt) {
        // One unreadable file is its own tile's problem, not the shelf's.
        match open(home, owner, &file.path).and_then(|file| file.map(head_of).transpose()) {
            Ok(Some(head)) => {
                asset.kind = known.unwrap_or_else(|| Kind::of_content(&head));
                asset.excerpt = excerpt(asset.kind, &head, redactor);
            }
            Ok(None) => asset.problem = Some("the file is gone".into()),
            Err(err) => asset.problem = Some(format!("could not be read: {err}")),
        }
    }
    if asset.problem.is_none() {
        let version = version_text(modified_ms, size);
        // Old inline PDF responses can remain immutable in the browser cache after an upgrade.
        let download = if asset.kind == Kind::Pdf { "&download=1" } else { "" };
        asset.src = Some(format!("{}?v={version}{download}", encode_path(&asset.id)));
    }
    Ok(asset)
}

fn head_of(mut file: File) -> io::Result<Vec<u8>> {
    read_head(&mut file)
}

fn excerpt(kind: Kind, head: &[u8], redactor: &Redactor) -> Option<String> {
    if !kind.has_excerpt() {
        return None;
    }
    let text = redactor.redact(&String::from_utf8_lossy(head));
    let cut: String = text.chars().take(EXCERPT_CHARS).collect();
    Some(cut.trim_end_matches(char::REPLACEMENT_CHARACTER).to_owned())
}

fn read_sidecar(home: &Path, owner: Owner, scan: &Scan, asset: &mut Asset, redactor: &Redactor) {
    let path = format!("{}{SIDECAR}", asset.path);
    match find(scan, &path).map(|found| &found.state) {
        None | Some(FileState::Writing) => return,
        Some(FileState::Unservable(why)) => {
            asset.problem = Some(format!("{path}: {why}"));
            return;
        }
        Some(FileState::Ready { .. }) => {}
    }
    match parse_sidecar(home, owner, &path) {
        Ok(sidecar) => {
            let text = |text: Option<String>| {
                text.map(|text| redactor.redact(text.trim())).filter(|text| !text.is_empty())
            };
            asset.title = text(sidecar.title);
            asset.caption = text(sidecar.caption);
            asset.order = sidecar.order;
        }
        Err(err) => asset.problem = Some(format!("{path}: {err:#}")),
    }
}

fn parse_sidecar(home: &Path, owner: Owner, path: &str) -> Result<Sidecar> {
    let file = open(home, owner, path)?.context("the file is gone")?;
    ensure!(file.metadata()?.len() <= SIDECAR_BYTES, "larger than {SIDECAR_BYTES} bytes");
    let mut text = String::new();
    file.take(SIDECAR_BYTES).read_to_string(&mut text)?;
    Ok(serde_json::from_str(&text)?)
}

fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The shelf of one owner as it is now.
pub(crate) fn shelf(home: &Path, store: &Store, owner: Owner) -> Result<Shelf> {
    describe(home, store, owner, &scan(home, owner)?)
}

/// Who has a shelf, with or without anything on it.
pub(crate) fn owners(home: &Path) -> Result<Vec<Owner>> {
    let mut owners = Vec::new();
    match fs::read_dir(shelves_dir(home)) {
        Ok(entries) => {
            for entry in entries {
                owners.extend(entry?.file_name().to_str().and_then(Owner::parse));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).context("could not list the asset shelves"),
    }
    Ok(owners)
}

/// The orchestrator's shelf and those of the newest items, and whether older ones were left out.
pub(crate) fn shelves(home: &Path, store: &Store) -> Result<(Vec<Shelf>, bool)> {
    let mut owners = owners(home)?;
    owners.sort_by_key(|owner| Reverse(owner.item_id().unwrap_or(i64::MAX)));
    let mut shelves = Vec::new();
    for owner in owners {
        let found = scan(home, owner)?;
        if found.is_empty() {
            continue;
        }
        if shelves.len() == MAX_SHELVES {
            return Ok((shelves, true));
        }
        shelves.push(describe(home, store, owner, &found)?);
    }
    Ok((shelves, false))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let dir =
                std::env::temp_dir().join(format!("aeon-assets-{name}-{}", now_ms().unwrap()));
            fs::create_dir_all(dir.join("tree")).unwrap();
            let home = Home(dir);
            attach(&home.0, Owner::Item(3), &home.tree()).unwrap();
            home
        }

        fn tree(&self) -> PathBuf {
            self.0.join("tree")
        }

        /// Publishes as an agent does, with a time that counts as settled.
        fn publish(&self, path: &str, content: &[u8], age_secs: u64) {
            let file = self.tree().join(LINK).join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, content).unwrap();
            let time = SystemTime::now() - Duration::from_secs(age_secs);
            File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        }

        fn shelf(&self) -> Shelf {
            let store = Store::open(Path::new(":memory:")).unwrap();
            shelf(&self.0, &store, Owner::Item(3)).unwrap()
        }

        fn open(&self, path: &str) -> Option<File> {
            open(&self.0, Owner::Item(3), path).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            if let Err(err) = fs::remove_dir_all(&self.0) {
                eprintln!("could not remove the asset fixture: {err}");
            }
        }
    }

    fn paths(shelf: &Shelf) -> Vec<&str> {
        shelf.assets.iter().map(|asset| asset.path.as_str()).collect()
    }

    #[test]
    fn a_dropped_file_is_listed_by_kind_without_ceremony() {
        let home = Home::new("kinds");
        let kinds = [
            ("shot.PNG", Kind::Image),
            ("drawing.svg", Kind::Image),
            ("run.webm", Kind::Video),
            ("paper.pdf", Kind::Pdf),
            ("page.html", Kind::Html),
            ("notes.md", Kind::Markdown),
            ("data.json", Kind::Json),
            ("change.patch", Kind::Diff),
            ("test output", Kind::Text),
        ];
        for (name, _) in kinds {
            home.publish(name, b"words", 60);
        }
        home.publish("core.bin", &[0, 159, 146, 150], 60);
        let shelf = home.shelf();
        for (name, kind) in kinds.into_iter().chain([("core.bin", Kind::File)]) {
            let asset = shelf.assets.iter().find(|asset| asset.path == name).unwrap();
            assert_eq!(asset.kind, kind, "{name}");
            assert!(asset.problem.is_none() && asset.src.is_some(), "{asset:?}");
            assert_eq!(asset.excerpt.is_some(), kind.has_excerpt(), "{name}");
        }
        let src = shelf.assets.iter().find(|asset| asset.path == "test output").unwrap();
        assert!(src.src.as_deref().unwrap().starts_with("3/test%20output?v="), "{src:?}");
    }

    #[test]
    fn a_sidecar_names_and_orders_its_file_and_a_broken_one_says_so() {
        let home = Home::new("sidecar");
        home.publish("new.png", b"x", 10);
        home.publish("old.png", b"x", 500);
        home.publish("last/first.png", b"x", 900);
        let meta = br#"{"title": " Chat, dark ", "caption": "ghp_abcdefghijklmnopqrstuvwxyz0123", "order": 1}"#;
        home.publish("last/first.png.meta.json", meta, 10);
        home.publish("old.png.meta.json", b"{title}", 10);
        home.publish("orphan.png.meta.json", b"{}", 800);
        let shelf = home.shelf();
        assert_eq!(paths(&shelf), ["last/first.png", "new.png", "old.png", "orphan.png.meta.json"]);
        let first = &shelf.assets[0];
        assert_eq!(first.title.as_deref(), Some("Chat, dark"));
        assert_eq!(first.caption.as_deref(), Some("[redacted]"));
        let old = &shelf.assets[2];
        assert!(old.src.is_some(), "the file is shown all the same");
        assert!(old.problem.as_deref().unwrap().starts_with("old.png.meta.json: "), "{old:?}");
        assert!(shelf.assets[3].problem.is_some(), "a misnamed sidecar is not dropped silently");
    }

    #[test]
    fn a_growing_file_is_one_change_until_it_settles() {
        let home = Home::new("settle");
        let file = home.tree().join(LINK).join("run.log");
        fs::write(&file, "one").unwrap();
        let first = scan(&home.0, Owner::Item(3)).unwrap();
        assert!(!first.is_settled());
        fs::write(&file, "one two").unwrap();
        assert_eq!(scan(&home.0, Owner::Item(3)).unwrap(), first);
        let writing = &home.shelf().assets[0];
        assert!(writing.writing && writing.src.is_none() && writing.size.is_none());

        home.publish("run.log", b"one two three", 5);
        let settled = scan(&home.0, Owner::Item(3)).unwrap();
        assert!(settled.is_settled() && settled != first);
    }

    /// Takes every right to `dir` away; false for root, whom that does not stop.
    fn lock(dir: &Path) -> bool {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
        fs::read_dir(dir).is_err()
    }

    #[test]
    fn an_unreadable_directory_is_listed_and_hides_nothing_else() {
        let home = Home::new("unreadable");
        home.publish("shot.png", b"x", 60);
        home.publish("in/private/secret.png", b"x", 60);
        home.publish("in/seen.png", b"x", 60);
        let shelf_dir = shelf_dir(&home.0, Owner::Item(3));
        let private = shelf_dir.join("in/private");
        if !lock(&private) {
            return;
        }
        let part = home.shelf();
        let look = || scan(&home.0, Owner::Item(3)).unwrap();
        let same = look() == look();
        lock(&shelf_dir);
        let whole = home.shelf();
        let store = Store::open(Path::new(":memory:")).unwrap();
        fs::create_dir_all(home.0.join("assets/4")).unwrap();
        fs::write(home.0.join("assets/4/other.txt"), "x").unwrap();
        let all = shelves(&home.0, &store).unwrap().0;
        for dir in [&shelf_dir, &private] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }

        let mut listed = paths(&part);
        listed.sort_unstable();
        assert_eq!(listed, ["in/private", "in/seen.png", "shot.png"]);
        let private = part.assets.iter().find(|asset| asset.path == "in/private").unwrap();
        let why = private.problem.as_deref().unwrap();
        assert!(why.contains("could not be read: Permission denied"), "{why}");
        assert!(private.src.is_none());
        assert!(same, "a standing failure is not a change at every look");
        assert_eq!(paths(&whole), [LINK]);
        assert!(whole.assets[0].problem.is_some() && home.open(LINK).is_none());
        let owners: Vec<_> = all.iter().map(|shelf| shelf.item_id).collect();
        assert_eq!(owners, [Some(4), Some(3)], "one bad shelf leaves the others alone");
    }

    #[test]
    fn a_long_shelf_keeps_what_arrived_last_with_its_sidecar() {
        let home = Home::new("long");
        for at in 0..MAX_FILES {
            home.publish(&format!("{at}.png"), b"x", 10);
        }
        home.publish("0.png.meta.json", b"{}", 10);
        assert!(!home.shelf().truncated, "a sidecar is not counted");
        // Past the clock tick that file times are taken from.
        std::thread::sleep(Duration::from_millis(50));
        home.publish("moved in.png", b"x", 90_000);
        home.publish("moved in.png.meta.json", br#"{"title": "Late"}"#, 90_000);
        let shelf = home.shelf();
        assert!(shelf.truncated && !shelf.scan_incomplete);
        assert_eq!(shelf.assets.len(), MAX_FILES);
        let late = shelf.assets.iter().find(|asset| asset.path == "moved in.png").unwrap();
        assert_eq!(late.title.as_deref(), Some("Late"));
        let oldest = shelf.assets.iter().min_by_key(|asset| asset.modified_at).unwrap();
        assert_eq!(oldest.path, "moved in.png", "kept although its own time is the oldest");
    }

    #[test]
    fn nothing_outside_the_shelf_opens_and_links_are_listed_as_a_problem() {
        let home = Home::new("outside");
        home.publish("in/shot.png", b"inside", 60);
        fs::write(home.0.join("secret"), "outside").unwrap();
        fs::write(home.tree().join(LINK).join(".hidden"), "hidden").unwrap();
        symlink(home.0.join("secret"), home.tree().join(LINK).join("link.txt")).unwrap();
        symlink(&home.0, home.tree().join(LINK).join("up")).unwrap();
        assert!(home.open("in/shot.png").is_some());
        for path in [
            "",
            "in",
            "..",
            "../../secret",
            "in/../../../secret",
            "/etc/passwd",
            "in//shot.png",
            "./in/shot.png",
            ".hidden",
            "link.txt",
            "up/secret",
            "in/shot.png/x",
            "nothing.png",
            "nul\0.png",
        ] {
            assert!(home.open(path).is_none(), "{path:?}");
        }
        let shelf = home.shelf();
        assert_eq!(shelf.assets.len(), 3, "{shelf:?}");
        for asset in shelf.assets.iter().filter(|asset| asset.path != "in/shot.png") {
            assert!(asset.src.is_none() && asset.problem.is_some(), "{asset:?}");
        }
    }

    #[test]
    fn a_shelf_outlives_the_tree_and_foreign_files_stay_in_it() {
        let home = Home::new("detach");
        let tree = home.tree();
        home.publish("shot.png", b"x", 60);
        attach(&home.0, Owner::Item(3), &tree).unwrap();
        detach(&home.0, Owner::Item(3), &tree).unwrap();
        detach(&home.0, Owner::Item(3), &tree).unwrap();
        assert!(!tree.join(".aeon").exists());
        assert_eq!(paths(&home.shelf()), ["shot.png"]);

        fs::create_dir_all(tree.join(LINK)).unwrap();
        fs::write(tree.join(LINK).join("own.png"), "x").unwrap();
        assert!(attach(&home.0, Owner::Item(3), &tree).is_err());
        detach(&home.0, Owner::Item(3), &tree).unwrap();
        assert!(tree.join(LINK).join("own.png").exists());
        fs::remove_dir_all(tree.join(".aeon")).unwrap();

        fs::create_dir(tree.join(".aeon")).unwrap();
        fs::write(tree.join(IGNORE_FILE), "/private\n").unwrap();
        assert!(attach(&home.0, Owner::Item(3), &tree).is_err());
        assert!(!tree.join(LINK).exists());
        symlink(&home.0, tree.join(LINK)).unwrap();
        detach(&home.0, Owner::Item(3), &tree).unwrap();
        assert_eq!(fs::read_link(tree.join(LINK)).unwrap(), home.0);
        assert_eq!(fs::read_to_string(tree.join(IGNORE_FILE)).unwrap(), "/private\n");
        fs::remove_dir_all(tree.join(".aeon")).unwrap();

        symlink(&home.0, tree.join(".aeon")).unwrap();
        assert!(attach(&home.0, Owner::Item(3), &tree).is_err());
        detach(&home.0, Owner::Item(3), &tree).unwrap();
        assert!(home.0.join("assets/3/shot.png").exists());
    }

    #[test]
    fn scanning_counts_hidden_entries_against_the_walk_budget() {
        let home = Home::new("walk-budget");
        let root = shelf_dir(&home.0, Owner::Item(3));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".hidden-a"), "").unwrap();
        fs::write(root.join(".hidden-b"), "").unwrap();

        let mut remaining = 1;
        let mut scan = Scan::default();
        walk(&root, "", 1, now_ms().unwrap(), &mut scan, &mut remaining);
        assert_eq!(remaining, 0);
        assert!(scan.scan_incomplete);
        assert!(scan.files.is_empty());
        assert!(!scan.is_empty(), "even a scan with no visible files has a warning to show");
        let store = Store::open(Path::new(":memory:")).unwrap();
        let shelf = describe(&home.0, &store, Owner::Item(3), &scan).unwrap();
        assert!(shelf.truncated && shelf.scan_incomplete);
    }

    #[test]
    fn only_canonical_owner_names_are_known() {
        assert_eq!(Owner::parse("orchestrator"), Some(Owner::Orchestrator));
        assert_eq!(Owner::parse("12"), Some(Owner::Item(12)));
        for name in ["", "0", "-1", "+1", "01", "..", "x", "1 "] {
            assert_eq!(Owner::parse(name), None, "{name:?}");
        }
    }
}
