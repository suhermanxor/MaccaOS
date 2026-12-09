//! RAM disk berbentuk pohon direktori.
//! Semua node disimpan dalam satu BTreeMap dengan kunci path absolut yang sudah
//! dinormalisasi (mis. "/home/catatan.txt"). Root "/" selalu ada dan tidak disimpan.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;

const MAX_NAME: usize = 32;
const MAX_PATH: usize = 128;
const MAX_NODES: usize = 512;
/// Batas total isi file, supaya heap tidak habis.
pub const MAX_TOTAL: usize = 512 * 1024;

#[derive(Debug)]
pub enum FsError {
    BadName,
    BadPath,
    NotFound,
    Exists,
    Full,
    NotDir,
    IsDir,
    NotEmpty,
}

impl FsError {
    pub fn msg(&self) -> &'static str {
        match self {
            FsError::BadName => "nama tidak valid (maks 32 huruf/angka/._-)",
            FsError::BadPath => "path tidak valid atau operasi tidak diizinkan",
            FsError::NotFound => "tidak ditemukan",
            FsError::Exists => "sudah ada",
            FsError::Full => "RAM disk penuh",
            FsError::NotDir => "bukan direktori",
            FsError::IsDir => "adalah direktori",
            FsError::NotEmpty => "direktori tidak kosong (pakai rm -r)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Dir,
    File,
}

enum Node {
    Dir,
    File(Vec<u8>),
}

pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: usize,
}

/// Ada perubahan yang belum disimpan ke disk, dan kapan perubahan terakhir (tick).
pub static DIRTY: AtomicBool = AtomicBool::new(false);
pub static LAST_CHANGE: AtomicU64 = AtomicU64::new(0);

fn changed() {
    LAST_CHANGE.store(crate::timer::ticks(), Ordering::Relaxed);
    DIRTY.store(true, Ordering::Relaxed);
}

pub struct RamFs {
    nodes: BTreeMap<String, Node>,
}

// ---------- fungsi path ----------

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Ubah `path` (absolut atau relatif terhadap `cwd`) jadi path absolut bersih.
/// Mendukung ".", ".." dan "//".
pub fn resolve(cwd: &str, path: &str) -> Result<String, FsError> {
    let mut parts: Vec<&str> = Vec::new();
    if !path.starts_with('/') {
        for p in cwd.split('/').filter(|s| !s.is_empty()) {
            parts.push(p);
        }
    }
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => {
                if !valid_name(name) {
                    return Err(FsError::BadName);
                }
                parts.push(name);
            }
        }
    }
    if parts.is_empty() {
        return Ok(String::from("/"));
    }
    let mut out = String::new();
    for p in parts {
        out.push('/');
        out.push_str(p);
    }
    if out.len() > MAX_PATH {
        return Err(FsError::BadPath);
    }
    Ok(out)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{}", name)
    } else {
        format!("{}/{}", dir, name)
    }
}

fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &path[..i],
    }
}

fn base_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dir_prefix(dir: &str) -> String {
    if dir == "/" {
        String::from("/")
    } else {
        format!("{}/", dir)
    }
}

// ---------- filesystem ----------

impl RamFs {
    pub const fn new() -> Self {
        Self { nodes: BTreeMap::new() }
    }

    pub fn used(&self) -> usize {
        self.nodes
            .values()
            .map(|n| match n {
                Node::File(v) => v.len(),
                Node::Dir => 0,
            })
            .sum()
    }

    pub fn file_count(&self) -> usize {
        self.nodes.values().filter(|n| matches!(n, Node::File(_))).count()
    }

    pub fn dir_count(&self) -> usize {
        self.nodes.values().filter(|n| matches!(n, Node::Dir)).count()
    }

    pub fn kind(&self, path: &str) -> Option<Kind> {
        if path == "/" {
            return Some(Kind::Dir);
        }
        self.nodes.get(path).map(|n| match n {
            Node::Dir => Kind::Dir,
            Node::File(_) => Kind::File,
        })
    }

    pub fn parent_is_dir(&self, path: &str) -> bool {
        self.kind(parent_of(path)) == Some(Kind::Dir)
    }

    fn check_parent(&self, path: &str) -> Result<(), FsError> {
        match self.kind(parent_of(path)) {
            Some(Kind::Dir) => Ok(()),
            Some(Kind::File) => Err(FsError::NotDir),
            None => Err(FsError::NotFound),
        }
    }

    fn check_room(&self) -> Result<(), FsError> {
        if self.nodes.len() >= MAX_NODES {
            Err(FsError::Full)
        } else {
            Ok(())
        }
    }

    /// Semua turunan (rekursif) dari sebuah direktori, sebagai path absolut.
    fn descendants(&self, dir: &str) -> Vec<String> {
        let prefix = dir_prefix(dir);
        self.nodes
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Isi satu direktori (tidak rekursif), terurut nama.
    pub fn list(&self, dir: &str) -> Result<Vec<Entry>, FsError> {
        match self.kind(dir) {
            None => return Err(FsError::NotFound),
            Some(Kind::File) => return Err(FsError::NotDir),
            Some(Kind::Dir) => {}
        }
        let prefix = dir_prefix(dir);
        let mut out = Vec::new();
        for (k, n) in self
            .nodes
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
        {
            let rest = &k[prefix.len()..];
            if rest.contains('/') {
                continue; // milik subdirektori
            }
            out.push(match n {
                Node::Dir => Entry { name: rest.to_string(), is_dir: true, size: 0 },
                Node::File(v) => Entry { name: rest.to_string(), is_dir: false, size: v.len() },
            });
        }
        Ok(out)
    }

    pub fn read(&self, path: &str) -> Result<&[u8], FsError> {
        match self.nodes.get(path) {
            Some(Node::File(v)) => Ok(v.as_slice()),
            Some(Node::Dir) => Err(FsError::IsDir),
            None if path == "/" => Err(FsError::IsDir),
            None => Err(FsError::NotFound),
        }
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        if self.kind(path).is_some() {
            return Err(FsError::Exists);
        }
        self.check_parent(path)?;
        self.check_room()?;
        self.nodes.insert(path.to_string(), Node::Dir);
        changed();
        Ok(())
    }

    pub fn touch(&mut self, path: &str) -> Result<(), FsError> {
        match self.kind(path) {
            Some(Kind::File) => return Ok(()),
            Some(Kind::Dir) => return Err(FsError::IsDir),
            None => {}
        }
        self.check_parent(path)?;
        self.check_room()?;
        self.nodes.insert(path.to_string(), Node::File(Vec::new()));
        changed();
        Ok(())
    }

    /// Timpa isi file (buat baru kalau belum ada).
    pub fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let old = match self.nodes.get(path) {
            Some(Node::File(v)) => v.len(),
            Some(Node::Dir) => return Err(FsError::IsDir),
            None => {
                if path == "/" {
                    return Err(FsError::IsDir);
                }
                self.check_parent(path)?;
                self.check_room()?;
                0
            }
        };
        if self.used() - old + data.len() > MAX_TOTAL {
            return Err(FsError::Full);
        }
        self.nodes.insert(path.to_string(), Node::File(data.to_vec()));
        changed();
        Ok(())
    }

    pub fn append(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        if self.used() + data.len() > MAX_TOTAL {
            return Err(FsError::Full);
        }
        match self.kind(path) {
            Some(Kind::Dir) => return Err(FsError::IsDir),
            Some(Kind::File) => {}
            None => {
                self.check_parent(path)?;
                self.check_room()?;
                self.nodes.insert(path.to_string(), Node::File(Vec::new()));
            }
        }
        if let Some(Node::File(v)) = self.nodes.get_mut(path) {
            v.extend_from_slice(data);
        }
        changed();
        Ok(())
    }

    pub fn remove(&mut self, path: &str, recursive: bool) -> Result<(), FsError> {
        match self.kind(path) {
            None => Err(FsError::NotFound),
            Some(Kind::File) => {
                self.nodes.remove(path);
                changed();
                Ok(())
            }
            Some(Kind::Dir) => {
                if path == "/" {
                    return Err(FsError::BadPath);
                }
                let kids = self.descendants(path);
                if !kids.is_empty() && !recursive {
                    return Err(FsError::NotEmpty);
                }
                for k in kids {
                    self.nodes.remove(&k);
                }
                self.nodes.remove(path);
                changed();
                Ok(())
            }
        }
    }

    /// Kalau `to` adalah direktori, hasilnya masuk ke dalamnya dengan nama yang sama.
    fn dest_path(&self, from: &str, to: &str) -> String {
        if self.kind(to) == Some(Kind::Dir) {
            join(to, base_of(from))
        } else {
            to.to_string()
        }
    }

    /// Salin satu file (belum mendukung salin folder).
    pub fn copy(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        match self.kind(from) {
            None => return Err(FsError::NotFound),
            Some(Kind::Dir) => return Err(FsError::IsDir),
            Some(Kind::File) => {}
        }
        let dest = self.dest_path(from, to);
        if self.kind(&dest).is_some() {
            return Err(FsError::Exists);
        }
        let data = self.read(from)?.to_vec();
        self.write(&dest, &data)
    }

    /// Pindah / ganti nama file atau folder (beserta isinya).
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        if from == "/" {
            return Err(FsError::BadPath);
        }
        let kind = self.kind(from).ok_or(FsError::NotFound)?;
        let dest = self.dest_path(from, to);
        if dest == from {
            return Ok(());
        }
        if self.kind(&dest).is_some() {
            return Err(FsError::Exists);
        }
        if kind == Kind::Dir && dest.starts_with(&dir_prefix(from)) {
            return Err(FsError::BadPath); // memindah folder ke dalam dirinya sendiri
        }
        self.check_parent(&dest)?;

        let kids = if kind == Kind::Dir { self.descendants(from) } else { Vec::new() };
        if let Some(node) = self.nodes.remove(from) {
            self.nodes.insert(dest.clone(), node);
        }
        for k in kids {
            if let Some(node) = self.nodes.remove(&k) {
                let nk = format!("{}{}", dest, &k[from.len()..]);
                self.nodes.insert(nk, node);
            }
        }
        changed();
        Ok(())
    }
}

impl RamFs {
    /// Serialisasi seluruh pohon (untuk disimpan ke disk).
    /// Format: jumlah node (u32), lalu per node: jenis (0=dir,1=file), panjang path (u16),
    /// path, dan untuk file: panjang data (u32) + data. Semua little-endian.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.nodes.len() as u32).to_le_bytes());
        for (path, node) in &self.nodes {
            let pb = path.as_bytes();
            match node {
                Node::Dir => out.push(0),
                Node::File(_) => out.push(1),
            }
            out.extend_from_slice(&(pb.len() as u16).to_le_bytes());
            out.extend_from_slice(pb);
            if let Node::File(v) = node {
                out.extend_from_slice(&(v.len() as u32).to_le_bytes());
                out.extend_from_slice(v);
            }
        }
        out
    }

    /// Bangun ulang pohon dari `snapshot`. Mengembalikan None kalau data tidak valid.
    pub fn restore(data: &[u8]) -> Option<RamFs> {
        fn take<'a>(d: &'a [u8], pos: &mut usize, n: usize) -> Option<&'a [u8]> {
            let end = pos.checked_add(n)?;
            let s = d.get(*pos..end)?;
            *pos = end;
            Some(s)
        }
        let mut pos = 0usize;
        let count = u32::from_le_bytes(take(data, &mut pos, 4)?.try_into().ok()?) as usize;
        if count > MAX_NODES {
            return None;
        }
        let mut fs = RamFs::new();
        for _ in 0..count {
            let kind = take(data, &mut pos, 1)?[0];
            let plen = u16::from_le_bytes(take(data, &mut pos, 2)?.try_into().ok()?) as usize;
            let path = core::str::from_utf8(take(data, &mut pos, plen)?).ok()?;
            if !path.starts_with('/') || path.len() > MAX_PATH {
                return None;
            }
            if path[1..].split('/').any(|c| !valid_name(c)) {
                return None;
            }
            if !fs.parent_is_dir(path) {
                return None;
            }
            match kind {
                0 => {
                    fs.nodes.insert(path.to_string(), Node::Dir);
                }
                1 => {
                    let dl = u32::from_le_bytes(take(data, &mut pos, 4)?.try_into().ok()?) as usize;
                    if dl > MAX_TOTAL {
                        return None;
                    }
                    let d = take(data, &mut pos, dl)?;
                    fs.nodes.insert(path.to_string(), Node::File(d.to_vec()));
                }
                _ => return None,
            }
        }
        if fs.used() > MAX_TOTAL {
            return None;
        }
        Some(fs)
    }
}

/// RAM disk global: dipakai bersama oleh shell dan aplikasi GUI.
/// Jangan menahan lock ini sambil memanggil `gui::launch`.
pub static FS: Mutex<RamFs> = Mutex::new(RamFs::new());

/// Isi awal RAM disk. Panggil sekali setelah heap aktif.
pub fn seed() {
    let mut fs = FS.lock();
    let _ = fs.mkdir("/home");
    let _ = fs.mkdir("/tmp");
    let _ = fs.write(
        "/README.txt",
        b"Selamat datang di MaccaOS!\nCoba: ls, cd home, mkdir proyek, edit catatan.txt, tree, gui\n",
    );
    let _ = fs.write("/about.txt", b"MaccaOS dibuat dengan Rust, untuk senang-senang.\n");
    let _ = fs.write("/home/catatan.txt", b"Catatan pertama di MaccaOS.\nEdit saya lalu tekan Ctrl+S.\n");
}
