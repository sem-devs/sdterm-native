//! The folder tree of the files pane: what is in a folder, and the list of rows to show when some
//! folders are open.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The most entries read from one folder. A folder with more (a package cache) shows the first of them
/// rather than freezing the window.
pub const MAX_ENTRIES: usize = 3000;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub entry: Entry,
    pub depth: usize,
    pub open: bool,
    /// Open, but what is in it has not arrived yet (a folder of another computer).
    pub loading: bool,
}

/// What is in `dir`: folders first, then files, each by name without regard to case. Names that
/// start with a dot are left out unless `hidden`.
pub fn list_dir(dir: &Path, hidden: bool) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<Entry> = read
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if !hidden && name.starts_with('.') {
                return None;
            }
            // A link to a folder is a folder to open; a link that leads nowhere is a file.
            let is_dir = e.path().is_dir();
            Some(Entry { name, path: e.path(), is_dir })
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

/// The rows of the tree under `root`, with the folders in `open` unfolded. `cache` keeps what was
/// read from each folder, so scrolling and clicking do not touch the disk.
pub fn flatten(
    root: &Path,
    open: &HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, Vec<Entry>>,
    hidden: bool,
) -> Vec<Row> {
    flatten_with(root, open, cache, &mut |dir| Some(list_dir(dir, hidden)))
}

/// The same, with the way to read a folder given: it may not have an answer yet (the folder is on
/// another computer and is being asked for), and then the folder shows as loading.
pub fn flatten_with(
    root: &Path,
    open: &HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, Vec<Entry>>,
    fetch: &mut dyn FnMut(&Path) -> Option<Vec<Entry>>,
) -> Vec<Row> {
    fn walk(
        dir: &Path,
        depth: usize,
        open: &HashSet<PathBuf>,
        cache: &mut HashMap<PathBuf, Vec<Entry>>,
        fetch: &mut dyn FnMut(&Path) -> Option<Vec<Entry>>,
        rows: &mut Vec<Row>,
    ) -> bool {
        let entries = match cache.get(dir) {
            Some(known) => known.clone(),
            None => match fetch(dir) {
                Some(read) => {
                    cache.insert(dir.to_path_buf(), read.clone());
                    read
                }
                None => return false,
            },
        };
        for entry in entries {
            let is_open = entry.is_dir && open.contains(&entry.path);
            let path = entry.path.clone();
            let at = rows.len();
            rows.push(Row { entry, depth, open: is_open, loading: false });
            if is_open && depth < 32 {
                let loaded = walk(&path, depth + 1, open, cache, fetch, rows);
                rows[at].loading = !loaded;
            }
        }
        true
    }
    let mut rows = Vec::new();
    walk(root, 0, open, cache, fetch, &mut rows);
    rows
}

/// The folder above `path`, if there is one.
pub fn parent_of(path: &Path) -> Option<PathBuf> {
    path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sdterm-tree-{name}-{}", crate::model::new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folders_come_first_then_files_by_name() {
        let dir = scratch("order");
        std::fs::create_dir(dir.join("zeta")).unwrap();
        std::fs::create_dir(dir.join("Alpha")).unwrap();
        std::fs::write(dir.join("b.txt"), "").unwrap();
        std::fs::write(dir.join("A.txt"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let names = |hidden| list_dir(&dir, hidden).into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(false), ["Alpha", "zeta", "A.txt", "b.txt"]);
        assert_eq!(names(true), ["Alpha", "zeta", ".hidden", "A.txt", "b.txt"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_folders_show_what_is_in_them_under_themselves() {
        let dir = scratch("tree");
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("src/deep/x.rs"), "").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        let mut cache = HashMap::new();
        let shown = |open: &HashSet<PathBuf>, cache: &mut _| {
            flatten(&dir, open, cache, false).into_iter().map(|r| (r.depth, r.entry.name)).collect::<Vec<_>>()
        };
        let mut open = HashSet::new();
        assert_eq!(shown(&open, &mut cache), [(0, "src".to_string()), (0, "README.md".to_string())]);
        open.insert(dir.join("src"));
        assert_eq!(
            shown(&open, &mut cache),
            [(0, "src".into()), (1, "deep".into()), (1, "main.rs".into()), (0, "README.md".into())]
        );
        open.insert(dir.join("src/deep"));
        assert_eq!(shown(&open, &mut cache).len(), 5);
        // A folder that was read once is not read again until the cache is cleared.
        std::fs::write(dir.join("later.txt"), "").unwrap();
        assert_eq!(shown(&open, &mut cache).len(), 5);
        cache.clear();
        assert_eq!(shown(&open, &mut cache).len(), 6);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_still_being_asked_for_shows_as_loading_and_fills_in_later() {
        let (root, sub) = (PathBuf::from("/srv"), PathBuf::from("/srv/app"));
        let entry = |name: &str, dir: bool| Entry { name: name.into(), path: PathBuf::from(format!("/srv/{name}")), is_dir: dir };
        let mut cache = HashMap::new();
        cache.insert(root.clone(), vec![entry("app", true), entry("notes.txt", false)]);
        let open: HashSet<PathBuf> = HashSet::from([sub.clone()]);
        let mut asked = Vec::new();
        let rows = flatten_with(&root, &open, &mut cache, &mut |d| {
            asked.push(d.to_path_buf());
            None
        });
        assert_eq!(asked, vec![sub.clone()], "only the unfolded folder is asked for");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].open && rows[0].loading && !rows[1].loading);
        // The answer comes, and the rows have it.
        cache.insert(sub.clone(), vec![Entry { name: "main.rs".into(), path: PathBuf::from("/srv/app/main.rs"), is_dir: false }]);
        let rows = flatten_with(&root, &open, &mut cache, &mut |_| panic!("nothing left to ask"));
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| !r.loading));
        // A root that has not arrived is nothing yet, not a crash.
        assert!(flatten_with(Path::new("/elsewhere"), &open, &mut HashMap::new(), &mut |_| None).is_empty());
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_empty() {
        assert!(list_dir(Path::new("/definitely/not/here"), false).is_empty());
    }

    #[test]
    fn the_parent_of_the_top_is_nothing() {
        assert_eq!(parent_of(Path::new("/a/b")), Some(PathBuf::from("/a")));
        assert_eq!(parent_of(Path::new("/a")), Some(PathBuf::from("/")));
        assert_eq!(parent_of(Path::new("/")), None);
    }
}
