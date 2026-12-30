use mercury_core::database::{
    SqliteStore,
    sql::{self, params},
};
use std::os::unix::fs::MetadataExt;
use std::{fs::File, io, os::fd::OwnedFd, path::Path};

use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};

pub const PAGE_ROWS: usize = 16;
const MAX_DEPTH: usize = 16;

pub struct Browser {
    stack: Vec<Directory>,
    rows: Vec<Row>,
    next_id: u64,
}

struct Directory {
    fd: OwnedFd,
    name: String,
}

pub struct Row {
    pub id: u64,
    pub name: String,
    pub directory: bool,
    stat: Stat,
}

pub struct Page<'a> {
    pub name: &'a str,
    pub more: bool,
    pub pages: usize,
    pub rows: &'a [Row],
    pub folder: Vec<String>,
}

// Keep only validated path components and file identity between sends.
// A retry always opens a new handle at offset zero, rooted at documents.
#[derive(Clone)]
pub struct Item {
    pub folder: Vec<String>,
    pub name: String,
    dev: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}
impl Item {
    fn capture(folder: Vec<String>, name: String, file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        if meta.len() > mercury_core::book::KINDLE_LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if !meta.is_file() || meta.len() == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            folder,
            name,
            dev: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
        })
    }
    fn valid(&self) -> bool {
        self.folder.len() < MAX_DEPTH
            && self.folder.iter().all(|s| visible_name(s))
            && visible_name(&self.name)
            && mercury_core::book::kind(&self.name).is_ok()
    }
    pub fn open(&self, browser: &Browser) -> io::Result<File> {
        if !self.valid() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut fd = rustix::io::fcntl_dupfd_cloexec(&browser.stack[0].fd, 0)?;
        for part in &self.folder {
            fd = fs::openat(&fd, part.as_str(), dir_flags(), Mode::empty())?;
        }
        let file = File::from(fs::openat(
            &fd,
            self.name.as_str(),
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        let meta = file.metadata()?;
        if !meta.is_file()
            || self.dev != meta.dev()
            || self.inode != meta.ino()
            || self.size != meta.len()
            || self.modified != (meta.mtime(), meta.mtime_nsec())
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(file)
    }
}

#[derive(Default)]
pub struct Draft {
    pub items: Vec<Item>,
    pub revision: u64,
}
impl Draft {
    pub fn load(db: &SqliteStore) -> io::Result<Self> {
        let items: Vec<Item> = db.read(|db| {
            db.prepare(
                "SELECT path,name,device,inode,size,modified,nanos
            FROM draft ORDER BY position LIMIT 65",
            )?
            .query_map([], |row| {
                let path: String = row.get(0)?;
                Ok(Item {
                    folder: if path.is_empty() {
                        vec![]
                    } else {
                        path.split('/').map(str::to_owned).collect()
                    },
                    name: row.get(1)?,
                    dev: row.get::<_, i64>(2)? as u64,
                    inode: row.get::<_, i64>(3)? as u64,
                    size: row.get(4)?,
                    modified: (row.get(5)?, row.get(6)?),
                })
            })?
            .collect()
        })?;
        if items.len() > 64 || !items.iter().all(Item::valid) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self { items, revision: 0 })
    }

    pub(crate) fn write(tx: &sql::Transaction<'_>, items: &[Item]) -> sql::Result<()> {
        tx.execute("DELETE FROM draft", [])?;
        let mut insert = tx.prepare(
            "INSERT INTO draft(position,path,name,device,inode,size,modified,nanos)
            VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for (pos, item) in items.iter().enumerate() {
            insert.execute(params![
                pos,
                item.folder.join("/"),
                item.name,
                item.dev as i64,
                item.inode as i64,
                item.size,
                item.modified.0,
                item.modified.1
            ])?;
        }
        Ok(())
    }

    fn save(&mut self, db: &SqliteStore, items: Vec<Item>) -> io::Result<()> {
        db.write(|tx| Self::write(tx, &items))?;
        self.items = items;
        self.revision += 1;
        Ok(())
    }
    pub fn index(&self, folder: &[String], name: &str) -> Option<usize> {
        self.items
            .iter()
            .position(|i| i.name == name && i.folder == folder)
    }
    pub fn toggle(&mut self, db: &SqliteStore, browser: &Browser, row: u64) -> io::Result<bool> {
        let folder = browser.folder();
        let (name, file) = browser.book(row)?;
        if let Some(index) = self.index(&folder, &name) {
            self.remove(db, index)?;
            return Ok(false);
        }
        if self.items.len() >= 64 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut list = self.items.clone();
        list.push(Item::capture(folder, name, &file)?);
        self.save(db, list)?;
        Ok(true)
    }
    pub fn remove(&mut self, db: &SqliteStore, index: usize) -> io::Result<()> {
        if index >= self.items.len() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut list = self.items.clone();
        list.remove(index);
        self.save(db, list)
    }
}

/// An inbox row is valid only for the current listing. The UI never supplies a path.
#[derive(Default)]
pub struct Inbox {
    next: u64,
    visible: Vec<Row>,
}

pub struct InboxItem {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub time: i64,
}

impl Inbox {
    pub fn reset(&mut self) {
        self.visible.clear();
    }

    pub fn list(
        &mut self,
        root: &Path,
        page: usize,
        limit: usize,
    ) -> io::Result<(usize, usize, Vec<InboxItem>)> {
        self.reset();
        let mut browser = match Browser::open(root) {
            Ok(browser) => browser,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((0, 1, vec![])),
            Err(e) => return Err(e),
        };
        browser.next_id = self.next.max(1);
        let pages = browser.list(page, limit, false)?.pages;
        let selected = page.min(pages - 1);
        if page != selected {
            browser.list(selected, limit, false)?;
        }
        self.next = browser.next_id;
        self.visible = browser.rows;
        let entries = self
            .visible
            .iter()
            .map(|row| InboxItem {
                id: row.id,
                name: row.name.clone(),
                size: row.stat.st_size as u64,
                time: row.stat.st_mtime,
            })
            .collect();
        Ok((selected, pages, entries))
    }

    #[cfg(test)]
    pub fn remove(&mut self, root: &Path, id: u64) -> io::Result<(String, u64, String)> {
        self.remove_with(root, id, |_, _, _| Ok(()))
    }
    pub fn remove_with(
        &mut self,
        root: &Path,
        id: u64,
        prepare: impl FnOnce(&str, u64, &str) -> io::Result<()>,
    ) -> io::Result<(String, u64, String)> {
        let visible = std::mem::take(&mut self.visible);
        let row = visible
            .iter()
            .find(|row| row.id == id && !row.directory)
            .ok_or(io::ErrorKind::NotFound)?;
        Self::remove_at(root, &row.name, Some(&row.stat), prepare)
    }

    pub fn remove_receipt(
        root: &Path,
        name: &str,
        prepare: impl FnOnce(&str, u64, &str) -> io::Result<()>,
    ) -> io::Result<()> {
        Self::remove_at(root, name, None, prepare).map(drop)
    }

    fn remove_at(
        root: &Path,
        name: &str,
        listed: Option<&Stat>,
        prepare: impl FnOnce(&str, u64, &str) -> io::Result<()>,
    ) -> io::Result<(String, u64, String)> {
        if !visible_name(name) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = fs::open(root, dir_flags(), Mode::empty())?;
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = File::from(fs::openat(&parent, name, flags, Mode::empty())?);
        let opened = fs::fstat(&file)?;
        if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile
            || listed.is_some_and(|expected| !same_file(expected, &opened))
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let meta = file.metadata()?;
        let stamp = format!("{:?}", meta.modified()?);
        prepare(name, meta.len(), &stamp)?;
        let current = fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_file(&opened, &current) {
            return Err(io::ErrorKind::NotFound.into());
        }
        fs::unlinkat(&parent, name, AtFlags::empty())?;
        Ok((name.to_owned(), meta.len(), stamp))
    }
}

impl Browser {
    pub fn open(root: &Path) -> io::Result<Self> {
        let fd = fs::open(root, dir_flags(), Mode::empty())?;
        Ok(Self {
            stack: vec![Directory {
                fd,
                name: "documents".to_owned(),
            }],
            rows: Vec::new(),
            next_id: 1,
        })
    }

    pub fn page(&mut self, page: usize) -> io::Result<Page<'_>> {
        self.list(page, PAGE_ROWS, true)
    }

    fn list(&mut self, page: usize, limit: usize, folders: bool) -> io::Result<Page<'_>> {
        if limit == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let skip = page.checked_mul(limit).ok_or(io::ErrorKind::InvalidInput)?;
        self.rows.clear();
        let here = self.stack.last().expect("root documents FD");
        let mut found = 0usize;
        for entry in Dir::read_from(&here.fd)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if !visible_name(name) {
                continue;
            }
            // Count off-page entries from d_type when available. Only the visible
            // page needs the full identity check and stat for each file.
            if found < skip || self.rows.len() == limit {
                let kind = entry.file_type();
                if kind != FileType::Unknown {
                    if (folders && kind == FileType::Directory)
                        || (kind == FileType::RegularFile && mercury_core::book::kind(name).is_ok())
                    {
                        found += 1;
                    }
                    continue;
                }
            }
            let stat = match fs::statat(&here.fd, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(rustix::io::Errno::NOENT) => continue,
                Err(error) => return Err(error.into()),
            };
            let file_type = FileType::from_raw_mode(stat.st_mode);
            if (!folders || file_type != FileType::Directory)
                && (file_type != FileType::RegularFile || mercury_core::book::kind(name).is_err())
            {
                continue;
            }
            found += 1;
            if found <= skip {
                continue;
            }
            if self.rows.len() == limit {
                continue;
            }
            self.rows.push(Row {
                id: self.next_id,
                name: name.to_owned(),
                directory: file_type == FileType::Directory,
                stat,
            });
            self.next_id = self
                .next_id
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidData)?;
        }
        Ok(Page {
            name: &here.name,
            folder: self.folder(),
            more: found.saturating_sub(skip) > limit,
            pages: found.div_ceil(limit).max(1),
            rows: &self.rows,
        })
    }

    pub fn enter(&mut self, id: u64) -> io::Result<()> {
        if self.stack.len() == MAX_DEPTH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "document hierarchy is too deep",
            ));
        }
        let (name, fd) = self.open_row(id, true)?;
        self.stack.push(Directory { fd, name });
        self.rows.clear();
        Ok(())
    }

    pub fn up(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
        self.rows.clear();
    }

    fn folder(&self) -> Vec<String> {
        self.stack.iter().skip(1).map(|d| d.name.clone()).collect()
    }

    pub fn book(&self, id: u64) -> io::Result<(String, File)> {
        let (name, fd) = self.open_row(id, false)?;
        Ok((name, File::from(fd)))
    }

    fn open_row(&self, id: u64, directory: bool) -> io::Result<(String, OwnedFd)> {
        let row = self
            .rows
            .iter()
            .find(|row| row.id == id && row.directory == directory)
            .ok_or(io::ErrorKind::NotFound)?;
        let here = self.stack.last().expect("root documents FD");
        let flags = if directory {
            dir_flags()
        } else {
            // NONBLOCK avoids hanging if a listed regular file was swapped for a FIFO.
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK
        };
        let fd = fs::openat(&here.fd, row.name.as_str(), flags, Mode::empty())?;
        let actual = fs::fstat(&fd)?;
        if actual.st_ino != row.stat.st_ino
            || actual.st_dev != row.stat.st_dev
            || FileType::from_raw_mode(actual.st_mode) != FileType::from_raw_mode(row.stat.st_mode)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "document entry changed",
            ));
        }
        Ok((row.name.clone(), fd))
    }
}

fn same_file(expected: &Stat, current: &Stat) -> bool {
    FileType::from_raw_mode(current.st_mode) == FileType::RegularFile
        && current.st_dev == expected.st_dev
        && current.st_ino == expected.st_ino
        && current.st_size == expected.st_size
        && current.st_mtime == expected.st_mtime
        && current.st_mtime_nsec == expected.st_mtime_nsec
        && current.st_ctime == expected.st_ctime
        && current.st_ctime_nsec == expected.st_ctime_nsec
}

fn visible_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.to_ascii_lowercase().ends_with(".sdr")
        && !name.contains('/')
        && !name.is_empty()
        && name.len() <= 255
        && name.chars().all(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn receipt_deletion_rechecks_identity_after_preparation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "first").unwrap();
        assert!(
            Inbox::remove_receipt(dir.path(), "test.txt", |_, _, _| {
                std::fs::rename(&path, dir.path().join("old.txt"))?;
                std::fs::write(&path, "other")
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"other");
    }

    // Pair this with the standalone GTK action test (test-inbox.c).
    #[test]
    #[ignore]
    fn inbox_ui_request_removes_only_the_test_file() {
        use crate::ipc::{Op, Request};
        let result = std::process::Command::new("./test-inbox-ui")
            .output()
            .unwrap();
        assert!(result.status.success());
        let request: Request = serde_json::from_slice(&result.stdout).unwrap();
        let Op::DeleteInbox { row, page } = request.op else {
            panic!("expected inbox deletion")
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("test.txt");
        std::fs::write(&file, b"sample").unwrap();
        let mut inbox = Inbox::default();
        let (_, _, entries) = inbox.list(root, page, 15).unwrap();
        assert_eq!(entries[0].id, row);
        let keep = root.join("other.txt");
        std::fs::write(&keep, b"untouched").unwrap();
        inbox.remove(root, row).unwrap();
        assert!(!file.exists());
        assert_eq!(std::fs::read(&keep).unwrap(), b"untouched");
        assert!(inbox.remove(root, row).is_err());
    }

    #[test]
    fn inbox_only_deletes_the_selected_unchanged_document() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut inbox = Inbox::default();
        assert!(
            inbox
                .list(&root.join("absent"), 0, 15)
                .unwrap()
                .2
                .is_empty()
        );
        std::fs::create_dir(root.join("folder")).unwrap();
        let first = root.join("note.txt");
        std::fs::write(&first, b"sample").unwrap();
        symlink(&first, root.join("link.txt")).unwrap();
        std::fs::write(root.join(".part.txt"), b"partial").unwrap();
        let (_, pages, rows) = inbox.list(root, 0, 15).unwrap();
        assert_eq!((pages, rows.len()), (1, 1));
        let id = rows[0].id;
        assert_eq!(rows[0].name, "note.txt");
        std::fs::write(&first, b"modified").unwrap();
        assert!(inbox.remove(root, id).is_err());
        let stale = inbox.list(root, 0, 15).unwrap().2[0].id;
        inbox.list(root, 0, 15).unwrap();
        assert!(inbox.remove(root, stale).is_err());
        let replaced = inbox.list(root, 0, 15).unwrap().2[0].id;
        std::fs::rename(&first, root.join("old.txt")).unwrap();
        std::fs::write(&first, b"replaced").unwrap();
        assert!(inbox.remove(root, replaced).is_err());
        let (_, pages, page) = inbox.list(root, 1, 1).unwrap();
        assert_eq!(pages, 2);
        let (name, _, _) = inbox.remove(root, page[0].id).unwrap();
        assert!(!root.join(name).exists());
        assert_eq!(inbox.list(root, 1, 1).unwrap().0, 0);
        assert!(root.join("link.txt").is_symlink());
        assert!(root.join("folder").is_dir());
    }

    #[test]
    fn swipe_pages_count_visible_rows_only() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..33 {
            std::fs::write(dir.path().join(format!("{n}.txt")), b"sample").unwrap();
        }
        std::fs::write(dir.path().join(".hidden.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("notes.sdr")).unwrap();
        std::fs::write(dir.path().join("other.exe"), b"x").unwrap();
        let mut browser = Browser::open(dir.path()).unwrap();
        let mut names = std::collections::HashSet::new();
        for page in [0, 1, 2] {
            let result = browser.page(page).unwrap();
            assert_eq!(result.pages, 3);
            assert_eq!(result.more, page < 2);
            for row in result.rows {
                assert!(names.insert(row.name.clone()));
            }
        }
        assert_eq!(names.len(), 33);
        assert_eq!(browser.page(1).unwrap().rows.len(), 16);
    }

    #[test]
    fn persistent_selection_is_path_scoped_and_requires_the_original_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["a", "b", "hidden.sdr", ".hidden"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("same.txt"), b"original").unwrap();
        }
        let mut b = Browser::open(root).unwrap();
        let state = tempfile::tempdir().unwrap();
        let db = SqliteStore::open(state.path()).unwrap();
        let mut d = Draft::load(&db).unwrap();
        for dir in ["a", "b"] {
            let p = b.page(0).unwrap();
            assert_eq!(p.rows.len(), 2);
            let folder = p.rows.iter().find(|r| r.name == dir).unwrap().id;
            b.enter(folder).unwrap();
            let row = b.page(0).unwrap().rows[0].id;
            assert!(d.toggle(&db, &b, row).unwrap());
            b.up();
        }
        let mut d = Draft::load(&db).unwrap();
        assert_eq!(d.items.len(), 2);
        assert!(d.items[1].open(&b).is_ok());
        d.remove(&db, 0).unwrap();
        std::fs::rename(root.join("b"), root.join("old")).unwrap();
        symlink("old", root.join("b")).unwrap();
        let d = Draft::load(&db).unwrap();
        assert_eq!(d.items.len(), 1);
        assert_eq!(d.items[0].folder, ["b"]);
        assert!(d.items[0].open(&b).is_err());
        assert!(root.join("a/same.txt").exists());
    }

    #[test]
    fn only_current_directory_fd_and_safe_books_are_selectable() {
        let documents = tempfile::tempdir().unwrap();
        let root = documents.path();
        std::fs::create_dir(root.join("books")).unwrap();
        std::fs::write(root.join("test.pdf"), b"book").unwrap();
        std::fs::write(root.join("app.sh"), b"script").unwrap();
        symlink("books", root.join("alias")).unwrap();
        symlink("test.pdf", root.join("link.pdf")).unwrap();
        let mut browser = Browser::open(root).unwrap();
        let rows = browser.page(0).unwrap().rows;
        assert_eq!(rows.len(), 2);
        let folder = rows.iter().find(|row| row.directory).unwrap().id;
        let book = rows.iter().find(|row| !row.directory).unwrap().id;
        assert!(browser.book(book).is_ok());
        std::fs::rename(root.join("test.pdf"), root.join("old.pdf")).unwrap();
        std::fs::write(root.join("test.pdf"), b"replacement").unwrap();
        assert!(browser.book(book).is_err());
        browser.enter(folder).unwrap();
        assert!(browser.book(book).is_err());
        assert!(browser.page(0).unwrap().rows.is_empty());
        browser.up();
        assert_eq!(browser.page(0).unwrap().rows.len(), 3);
    }
}
