//! `kubiq.sftp`: an SFTP v3 client (draft-ietf-secsh-filexfer-02), blocking, over the pipe of an
//! `ssh -s … sftp` child the host spawned from an SSH profile. The driver never opens a socket
//! and never sees a key: the profile's `ssh` already did the login.

use std::io::{Read, Write};
use std::ops::Range;
use std::time::Duration;

use super::common::param;
use crate::cred::{Credential, Transport};
use crate::model::{
    Entry, EntryKind, Listing, ObjMeta, ObjRef, ObjectStore, PutMeta, Result, Root, StoreError,
};
use crate::spec::{AuthKind, AuthOption, Caps, DriverSpec, FieldKind, FieldSpec, Params};

pub const ID: &str = "kubiq.sftp";

// Packet types.
const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

// Status codes.
const FX_OK: u32 = 0;
const FX_EOF: u32 = 1;
const FX_NO_SUCH_FILE: u32 = 2;
const FX_PERMISSION_DENIED: u32 = 3;
const FX_OP_UNSUPPORTED: u32 = 8;

// Attribute flags.
const ATTR_SIZE: u32 = 0x1;
const ATTR_UIDGID: u32 = 0x2;
const ATTR_PERMISSIONS: u32 = 0x4;
const ATTR_ACMODTIME: u32 = 0x8;
const ATTR_EXTENDED: u32 = 0x8000_0000;

// Open flags.
const OPEN_READ: u32 = 0x1;
const OPEN_WRITE: u32 = 0x2;
const OPEN_CREAT: u32 = 0x8;
const OPEN_TRUNC: u32 = 0x10;

/// The bytes one READ or WRITE asks for. Every server takes 32 KiB.
const CHUNK: u32 = 32 * 1024;

/// The largest packet the client accepts.
const MAX_PACKET: u32 = 4 * 1024 * 1024;

pub fn spec() -> DriverSpec {
    DriverSpec {
        id: ID.into(),
        label: "SFTP".into(),
        caps: Caps {
            write: true,
            server_copy: false,
            presign: false,
            real_dirs: true,
            many_roots: false,
        },
        fields: vec![FieldSpec {
            key: "root".into(),
            label: "Root folder".into(),
            kind: FieldKind::Path,
            required: false,
            default: None,
            help: Some("Empty: the login folder of the SSH account.".into()),
        }],
        auth: vec![AuthOption {
            id: "ssh".into(),
            label: "SSH profile".into(),
            kind: AuthKind::SshProfile,
        }],
    }
}

pub fn connect(params: &Params, cred: Credential) -> Result<Box<dyn ObjectStore>> {
    let Credential::Transport(t) = cred else {
        return Err(StoreError::Config(format!(
            "SFTP needs an SSH profile, not {cred:?}"
        )));
    };
    Ok(Box::new(Sftp::open(t, param(params, "root"))?))
}

// --- the wire ---

#[derive(Default)]
struct Buf(Vec<u8>);

impl Buf {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v);
        self
    }
    fn str(&mut self, v: &str) -> &mut Self {
        self.bytes(v.as_bytes())
    }
}

struct Cur<'a> {
    b: &'a [u8],
}

fn short() -> StoreError {
    StoreError::Other("the SFTP server sent a short packet".into())
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.b.len() < n {
            return Err(short());
        }
        let (h, t) = self.b.split_at(n);
        self.b = t;
        Ok(h)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| short())?,
        ))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().map_err(|_| short())?,
        ))
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Attrs {
    size: Option<u64>,
    uid_gid: Option<(u32, u32)>,
    perms: Option<u32>,
    mtime: Option<u32>,
}

impl Attrs {
    fn read(c: &mut Cur) -> Result<Attrs> {
        let flags = c.u32()?;
        let mut a = Attrs::default();
        if flags & ATTR_SIZE != 0 {
            a.size = Some(c.u64()?);
        }
        if flags & ATTR_UIDGID != 0 {
            a.uid_gid = Some((c.u32()?, c.u32()?));
        }
        if flags & ATTR_PERMISSIONS != 0 {
            a.perms = Some(c.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            let _atime = c.u32()?;
            a.mtime = Some(c.u32()?);
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..c.u32()? {
                c.bytes()?;
                c.bytes()?;
            }
        }
        Ok(a)
    }

    fn write(&self, b: &mut Buf) {
        let mut flags = 0;
        flags |= if self.size.is_some() { ATTR_SIZE } else { 0 };
        flags |= if self.uid_gid.is_some() {
            ATTR_UIDGID
        } else {
            0
        };
        flags |= if self.perms.is_some() {
            ATTR_PERMISSIONS
        } else {
            0
        };
        flags |= if self.mtime.is_some() {
            ATTR_ACMODTIME
        } else {
            0
        };
        b.u32(flags);
        if let Some(s) = self.size {
            b.u64(s);
        }
        if let Some((u, g)) = self.uid_gid {
            b.u32(u).u32(g);
        }
        if let Some(p) = self.perms {
            b.u32(p);
        }
        if let Some(m) = self.mtime {
            b.u32(m).u32(m);
        }
    }

    fn kind(&self) -> EntryKind {
        match self.perms.map(|p| p & 0o170000) {
            Some(0o040000) => EntryKind::Dir,
            Some(0o120000) => EntryKind::Link,
            _ => EntryKind::Object,
        }
    }
}

/// `rwxr-xr-x` from a mode.
fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let m = (mode >> shift) & 7;
        s.push(if m & 4 != 0 { 'r' } else { '-' });
        s.push(if m & 2 != 0 { 'w' } else { '-' });
        s.push(if m & 1 != 0 { 'x' } else { '-' });
    }
    s
}

fn io_err(e: std::io::Error) -> StoreError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        StoreError::Connect("the SSH connection closed".into())
    } else {
        StoreError::Connect(format!("the SSH connection failed: {e}"))
    }
}

/// The status of a STATUS packet as an error; `Ok` for `SSH_FX_OK`.
fn status(c: &mut Cur, what: &str) -> Result<()> {
    let code = c.u32()?;
    let msg = c.string().unwrap_or_default();
    let detail = if msg.is_empty() {
        format!("{what}: SFTP status {code}")
    } else {
        format!("{what}: {msg}")
    };
    match code {
        FX_OK => Ok(()),
        FX_NO_SUCH_FILE => Err(StoreError::NotFound(detail)),
        FX_PERMISSION_DENIED => Err(StoreError::Denied(detail)),
        FX_OP_UNSUPPORTED => Err(StoreError::Unsupported(detail)),
        _ => Err(StoreError::Other(detail)),
    }
}

fn unexpected(kind: u8, what: &str) -> StoreError {
    StoreError::Other(format!("{what}: the SFTP server sent packet type {kind}"))
}

pub struct Sftp {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    _guard: Box<dyn Send>,
    next: u32,
    base: String,
}

impl Sftp {
    fn open(t: Transport, root: Option<&str>) -> Result<Sftp> {
        let mut s = Sftp {
            reader: t.reader,
            writer: t.writer,
            _guard: t.guard,
            next: 1,
            base: String::new(),
        };
        let mut init = Buf::default();
        init.u32(3);
        s.send(INIT, &init.0)?;
        let (kind, body) = s.recv()?;
        if kind != VERSION {
            return Err(unexpected(kind, "SFTP handshake"));
        }
        let version = Cur { b: &body }.u32()?;
        if version < 3 {
            return Err(StoreError::Connect(format!(
                "the SFTP server speaks version {version}, not 3"
            )));
        }
        s.base = s.realpath(root.unwrap_or("."))?;
        Ok(s)
    }

    fn send(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let mut head = Buf::default();
        head.u32(body.len() as u32 + 1).u8(kind);
        self.writer.write_all(&head.0).map_err(io_err)?;
        self.writer.write_all(body).map_err(io_err)?;
        self.writer.flush().map_err(io_err)
    }

    fn recv(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut len = [0u8; 4];
        self.reader.read_exact(&mut len).map_err(io_err)?;
        let len = u32::from_be_bytes(len);
        if len == 0 || len > MAX_PACKET {
            return Err(StoreError::Other(format!(
                "the SFTP server sent a packet of {len} bytes"
            )));
        }
        let mut body = vec![0u8; len as usize];
        self.reader.read_exact(&mut body).map_err(io_err)?;
        let kind = body.remove(0);
        Ok((kind, body))
    }

    /// One request and its answer: the answer's type and its body after the request id.
    fn request(&mut self, kind: u8, fill: impl FnOnce(&mut Buf)) -> Result<(u8, Vec<u8>)> {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        let mut b = Buf::default();
        b.u32(id);
        fill(&mut b);
        self.send(kind, &b.0)?;
        let (kind, mut body) = self.recv()?;
        let mut c = Cur { b: &body };
        if c.u32()? != id {
            return Err(StoreError::Other(
                "the SFTP server answered another request".into(),
            ));
        }
        body.drain(..4);
        Ok((kind, body))
    }

    /// A request answered by a STATUS.
    fn simple(&mut self, kind: u8, what: &str, fill: impl FnOnce(&mut Buf)) -> Result<()> {
        let (k, body) = self.request(kind, fill)?;
        if k != STATUS {
            return Err(unexpected(k, what));
        }
        status(&mut Cur { b: &body }, what)
    }

    fn realpath(&mut self, path: &str) -> Result<String> {
        let (k, body) = self.request(REALPATH, |b| {
            b.str(path);
        })?;
        let mut c = Cur { b: &body };
        match k {
            NAME if c.u32()? >= 1 => c.string(),
            STATUS => status(&mut c, path).and_then(|_| Err(unexpected(k, path))),
            _ => Err(unexpected(k, path)),
        }
    }

    fn stat_path(&mut self, kind: u8, path: &str) -> Result<Attrs> {
        let (k, body) = self.request(kind, |b| {
            b.str(path);
        })?;
        let mut c = Cur { b: &body };
        match k {
            ATTRS => Attrs::read(&mut c),
            STATUS => status(&mut c, path).and_then(|_| Err(unexpected(k, path))),
            _ => Err(unexpected(k, path)),
        }
    }

    fn handle(&mut self, kind: u8, path: &str, fill: impl FnOnce(&mut Buf)) -> Result<Vec<u8>> {
        let (k, body) = self.request(kind, fill)?;
        let mut c = Cur { b: &body };
        match k {
            HANDLE => Ok(c.bytes()?.to_vec()),
            STATUS => status(&mut c, path).and_then(|_| Err(unexpected(k, path))),
            _ => Err(unexpected(k, path)),
        }
    }

    fn close(&mut self, h: &[u8]) -> Result<()> {
        self.simple(CLOSE, "close", |b| {
            b.bytes(h);
        })
    }

    fn open_file(&mut self, path: &str, flags: u32) -> Result<Vec<u8>> {
        self.handle(OPEN, path, |b| {
            b.str(path).u32(flags);
            Attrs::default().write(b);
        })
    }

    /// One READ: `None` at the end of the file.
    fn read_at(&mut self, h: &[u8], offset: u64, len: u32, path: &str) -> Result<Option<Vec<u8>>> {
        let (k, body) = self.request(READ, |b| {
            b.bytes(h).u64(offset).u32(len);
        })?;
        let mut c = Cur { b: &body };
        match k {
            DATA => Ok(Some(c.bytes()?.to_vec())),
            STATUS => {
                let code = Cur { b: &body }.u32()?;
                if code == FX_EOF {
                    return Ok(None);
                }
                status(&mut c, path).and_then(|_| Err(unexpected(k, path)))
            }
            _ => Err(unexpected(k, path)),
        }
    }

    fn write_at(&mut self, h: &[u8], offset: u64, data: &[u8], path: &str) -> Result<()> {
        self.simple(WRITE, path, |b| {
            b.bytes(h).u64(offset).bytes(data);
        })
    }

    /// The whole directory: name and attributes, without `.` and `..`.
    fn read_dir(&mut self, path: &str) -> Result<Vec<(String, Attrs)>> {
        let h = self.handle(OPENDIR, path, |b| {
            b.str(path);
        })?;
        let mut out = Vec::new();
        let res = loop {
            let (k, body) = match self.request(READDIR, |b| {
                b.bytes(&h);
            }) {
                Ok(v) => v,
                Err(e) => break Err(e),
            };
            let mut c = Cur { b: &body };
            match k {
                NAME => {
                    let parse = |c: &mut Cur, out: &mut Vec<(String, Attrs)>| -> Result<()> {
                        for _ in 0..c.u32()? {
                            let name = c.string()?;
                            let _long = c.bytes()?;
                            let attrs = Attrs::read(c)?;
                            if name != "." && name != ".." {
                                out.push((name, attrs));
                            }
                        }
                        Ok(())
                    };
                    if let Err(e) = parse(&mut c, &mut out) {
                        break Err(e);
                    }
                }
                STATUS if Cur { b: &body }.u32()? == FX_EOF => break Ok(()),
                STATUS => break status(&mut c, path),
                _ => break Err(unexpected(k, path)),
            }
        };
        let closed = self.close(&h);
        res.and(closed).map(|_| out)
    }

    /// The server path of a key inside a root. An empty root is the base folder.
    fn full(&self, root: &str, key: &str) -> String {
        let base = if root.is_empty() {
            self.base.as_str()
        } else {
            root
        };
        let key = key.trim_matches('/');
        if key.is_empty() {
            base.to_string()
        } else if base.ends_with('/') {
            format!("{base}{key}")
        } else {
            format!("{base}/{key}")
        }
    }

    /// Streams `path` from `start` to `end` (or the end of the file) into `sink`.
    fn pump(
        &mut self,
        path: &str,
        start: u64,
        end: Option<u64>,
        sink: &mut dyn Write,
    ) -> Result<u64> {
        let h = self.open_file(path, OPEN_READ)?;
        let mut offset = start;
        let res = loop {
            let want = match end {
                Some(e) if offset >= e => break Ok(()),
                Some(e) => (e - offset).min(u64::from(CHUNK)) as u32,
                None => CHUNK,
            };
            match self.read_at(&h, offset, want, path) {
                Ok(Some(data)) if !data.is_empty() => {
                    if let Err(e) = sink.write_all(&data) {
                        break Err(StoreError::Other(format!("cannot write the data: {e}")));
                    }
                    offset += data.len() as u64;
                }
                Ok(_) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        let closed = self.close(&h);
        res.and(closed).map(|_| offset - start)
    }
}

/// Sends what is written into an open remote file.
struct RemoteWriter<'a> {
    s: &'a mut Sftp,
    h: Vec<u8>,
    path: String,
    offset: u64,
    error: Option<StoreError>,
}

impl Write for RemoteWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = buf.len().min(CHUNK as usize);
        if let Err(e) = self.s.write_at(&self.h, self.offset, &buf[..n], &self.path) {
            let msg = e.to_string();
            self.error = Some(e);
            return Err(std::io::Error::other(msg));
        }
        self.offset += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Sftp {
    /// Writes everything `src` gives into `path`, created or truncated.
    fn upload(&mut self, path: &str, src: &mut dyn Read) -> Result<()> {
        let h = self.open_file(path, OPEN_WRITE | OPEN_CREAT | OPEN_TRUNC)?;
        let mut w = RemoteWriter {
            s: self,
            h: h.clone(),
            path: path.to_string(),
            offset: 0,
            error: None,
        };
        let res = std::io::copy(src, &mut w).map(|_| ()).map_err(|e| {
            w.error
                .take()
                .unwrap_or_else(|| StoreError::Other(format!("cannot read the source: {e}")))
        });
        let closed = self.close(&h);
        res.and(closed)
    }
}

impl ObjectStore for Sftp {
    fn ping(&mut self) -> Result<()> {
        self.realpath(".").map(|_| ())
    }

    fn roots(&mut self) -> Result<Vec<Root>> {
        Ok(vec![Root {
            name: self.base.clone(),
            created: None,
        }])
    }

    fn list(&mut self, root: &str, prefix: &str, _cursor: Option<&str>) -> Result<Listing> {
        let path = self.full(root, prefix);
        let prefix = if prefix.is_empty() || prefix.ends_with('/') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        let mut entries: Vec<Entry> = self
            .read_dir(&path)?
            .into_iter()
            .map(|(name, a)| {
                let kind = a.kind();
                let key = if kind == EntryKind::Dir {
                    format!("{prefix}{name}/")
                } else {
                    format!("{prefix}{name}")
                };
                Entry {
                    name,
                    key,
                    kind,
                    size: if kind == EntryKind::Object {
                        a.size
                    } else {
                        None
                    },
                    modified: a.mtime.map(i64::from),
                }
            })
            .collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Listing {
            entries,
            cursor: None,
        })
    }

    fn stat(&mut self, at: &ObjRef) -> Result<ObjMeta> {
        let path = self.full(&at.root, &at.key);
        let a = self.stat_path(STAT, &path)?;
        let mut extra = Vec::new();
        if let Some(p) = a.perms {
            extra.push((
                "Permissions".into(),
                format!("{} ({:o})", mode_string(p), p & 0o7777),
            ));
        }
        if let Some((u, g)) = a.uid_gid {
            extra.push(("Owner".into(), format!("{u}:{g}")));
        }
        if let Ok(l) = self.stat_path(LSTAT, &path)
            && l.kind() == EntryKind::Link
        {
            extra.push(("Link".into(), "yes".into()));
        }
        Ok(ObjMeta {
            size: a.size.unwrap_or(0),
            modified: a.mtime.map(i64::from),
            etag: None,
            content_type: None,
            extra,
        })
    }

    fn read(
        &mut self,
        at: &ObjRef,
        range: Option<Range<u64>>,
        sink: &mut dyn Write,
    ) -> Result<u64> {
        let path = self.full(&at.root, &at.key);
        match range {
            Some(r) if r.start >= r.end => Ok(0),
            Some(r) => self.pump(&path, r.start, Some(r.end), sink),
            None => self.pump(&path, 0, None, sink),
        }
    }

    fn write(
        &mut self,
        at: &ObjRef,
        src: &mut dyn Read,
        _len: Option<u64>,
        _meta: &PutMeta,
    ) -> Result<()> {
        if at.key.trim_matches('/').is_empty() {
            return Err(StoreError::Config("a file needs a name".into()));
        }
        let path = self.full(&at.root, &at.key);
        self.upload(&path, src)
    }

    fn delete(&mut self, at: &ObjRef) -> Result<()> {
        if at.key.trim_matches('/').is_empty() {
            return Err(StoreError::Config("cannot delete the root folder".into()));
        }
        let path = self.full(&at.root, &at.key);
        if at.key.ends_with('/') {
            self.simple(RMDIR, &path, |b| {
                b.str(&path);
            })
        } else {
            self.simple(REMOVE, &path, |b| {
                b.str(&path);
            })
        }
    }

    /// A read and a write through Kubiq, through memory: SFTP v3 has no server-side copy.
    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> Result<()> {
        if from.key.ends_with('/') {
            return Err(StoreError::Unsupported("copy a folder file by file".into()));
        }
        let mut buf = Vec::new();
        self.read(from, None, &mut buf)?;
        self.write(
            to,
            &mut buf.as_slice(),
            Some(buf.len() as u64),
            &PutMeta::default(),
        )
    }

    fn mkdir(&mut self, at: &ObjRef) -> Result<()> {
        let path = self.full(&at.root, &at.key);
        self.simple(MKDIR, &path, |b| {
            b.str(&path);
            Attrs::default().write(b);
        })
    }

    fn presign(&mut self, _at: &ObjRef, _ttl: Duration) -> Result<Option<String>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::thread;

    use super::*;

    /// An in-memory SFTP v3 server: enough of the protocol for the client's requests.
    struct Fake {
        files: BTreeMap<String, Vec<u8>>,
        dirs: Vec<String>,
        handles: HashMap<Vec<u8>, (String, bool)>,
        next: u32,
    }

    fn reply(w: &mut impl Write, kind: u8, id: u32, fill: impl FnOnce(&mut Buf)) {
        let mut b = Buf::default();
        b.u32(id);
        fill(&mut b);
        let mut head = Buf::default();
        head.u32(b.0.len() as u32 + 1).u8(kind);
        w.write_all(&head.0).unwrap();
        w.write_all(&b.0).unwrap();
    }

    fn status_reply(w: &mut impl Write, id: u32, code: u32) {
        reply(w, STATUS, id, |b| {
            b.u32(code).str("msg").str("");
        });
    }

    impl Fake {
        fn attrs(&self, path: &str) -> Option<Attrs> {
            if self.dirs.iter().any(|d| d == path) {
                return Some(Attrs {
                    perms: Some(0o040755),
                    mtime: Some(7),
                    ..Attrs::default()
                });
            }
            self.files.get(path).map(|f| Attrs {
                size: Some(f.len() as u64),
                perms: Some(0o100644),
                uid_gid: Some((1000, 1000)),
                mtime: Some(9),
            })
        }

        fn serve(mut self, mut r: impl Read, mut w: impl Write) {
            loop {
                let mut len = [0u8; 4];
                if r.read_exact(&mut len).is_err() {
                    return;
                }
                let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
                r.read_exact(&mut body).unwrap();
                let kind = body.remove(0);
                let mut c = Cur { b: &body };
                if kind == INIT {
                    let mut b = Buf::default();
                    b.u32(5).u8(VERSION).u32(3);
                    w.write_all(&b.0).unwrap();
                    continue;
                }
                let id = c.u32().unwrap();
                match kind {
                    REALPATH => {
                        let p = c.string().unwrap();
                        let p = if p == "." { "/home/u".to_string() } else { p };
                        reply(&mut w, NAME, id, |b| {
                            b.u32(1).str(&p).str(&p).u32(0);
                        });
                    }
                    STAT | LSTAT => {
                        let p = c.string().unwrap();
                        match self.attrs(&p) {
                            Some(a) => reply(&mut w, ATTRS, id, |b| a.write(b)),
                            None => status_reply(&mut w, id, FX_NO_SUCH_FILE),
                        }
                    }
                    OPENDIR => {
                        let p = c.string().unwrap();
                        self.next += 1;
                        let h = format!("d{}", self.next).into_bytes();
                        self.handles.insert(h.clone(), (p, false));
                        reply(&mut w, HANDLE, id, |b| {
                            b.bytes(&h);
                        });
                    }
                    READDIR => {
                        let h = c.bytes().unwrap().to_vec();
                        let (dir, done) = self.handles.get(&h).cloned().unwrap();
                        if done {
                            status_reply(&mut w, id, FX_EOF);
                            continue;
                        }
                        self.handles.insert(h, (dir.clone(), true));
                        let pre = format!("{dir}/");
                        let names: Vec<String> = self
                            .files
                            .keys()
                            .chain(self.dirs.iter())
                            .filter_map(|p| p.strip_prefix(&pre))
                            .filter(|n| !n.is_empty() && !n.contains('/'))
                            .map(str::to_string)
                            .collect();
                        let me = &self;
                        reply(&mut w, NAME, id, |b| {
                            b.u32(names.len() as u32 + 1);
                            b.str(".").str(".");
                            Attrs::default().write(b);
                            for n in &names {
                                b.str(n).str(n);
                                me.attrs(&format!("{pre}{n}")).unwrap().write(b);
                            }
                        });
                    }
                    OPEN => {
                        let p = c.string().unwrap();
                        let flags = c.u32().unwrap();
                        if flags & OPEN_CREAT != 0 {
                            let f = self.files.entry(p.clone()).or_default();
                            if flags & OPEN_TRUNC != 0 {
                                f.clear();
                            }
                        } else if !self.files.contains_key(&p) {
                            status_reply(&mut w, id, FX_NO_SUCH_FILE);
                            continue;
                        }
                        self.next += 1;
                        let h = format!("f{}", self.next).into_bytes();
                        self.handles.insert(h.clone(), (p, false));
                        reply(&mut w, HANDLE, id, |b| {
                            b.bytes(&h);
                        });
                    }
                    READ => {
                        let h = c.bytes().unwrap().to_vec();
                        let (off, len) = (c.u64().unwrap() as usize, c.u32().unwrap() as usize);
                        let f = &self.files[&self.handles[&h].0];
                        if off >= f.len() {
                            status_reply(&mut w, id, FX_EOF);
                        } else {
                            // Answer short reads, as real servers may.
                            let end = (off + len.min(5)).min(f.len());
                            let data = f[off..end].to_vec();
                            reply(&mut w, DATA, id, |b| {
                                b.bytes(&data);
                            });
                        }
                    }
                    WRITE => {
                        let h = c.bytes().unwrap().to_vec();
                        let off = c.u64().unwrap() as usize;
                        let data = c.bytes().unwrap().to_vec();
                        let f = self.files.get_mut(&self.handles[&h].0).unwrap();
                        if f.len() < off + data.len() {
                            f.resize(off + data.len(), 0);
                        }
                        f[off..off + data.len()].copy_from_slice(&data);
                        status_reply(&mut w, id, FX_OK);
                    }
                    CLOSE => {
                        let h = c.bytes().unwrap().to_vec();
                        self.handles.remove(&h);
                        status_reply(&mut w, id, FX_OK);
                    }
                    REMOVE => {
                        let p = c.string().unwrap();
                        let code = if self.files.remove(&p).is_some() {
                            FX_OK
                        } else {
                            FX_NO_SUCH_FILE
                        };
                        status_reply(&mut w, id, code);
                    }
                    MKDIR => {
                        let p = c.string().unwrap();
                        self.dirs.push(p);
                        status_reply(&mut w, id, FX_OK);
                    }
                    RMDIR => {
                        let p = c.string().unwrap();
                        let code = if p.starts_with("/home/u/secret") {
                            FX_PERMISSION_DENIED
                        } else {
                            FX_OK
                        };
                        self.dirs.retain(|d| *d != p);
                        status_reply(&mut w, id, code);
                    }
                    _ => status_reply(&mut w, id, FX_OP_UNSUPPORTED),
                }
                w.flush().unwrap();
            }
        }
    }

    fn client() -> Box<dyn ObjectStore> {
        let (cr, sw) = std::io::pipe().unwrap();
        let (sr, cw) = std::io::pipe().unwrap();
        let fake = Fake {
            files: BTreeMap::from([("/home/u/a.txt".to_string(), b"hello world".to_vec())]),
            dirs: vec![
                "/home/u".into(),
                "/home/u/docs".into(),
                "/home/u/secret".into(),
            ],
            handles: HashMap::new(),
            next: 0,
        };
        thread::spawn(move || fake.serve(sr, sw));
        let t = Transport {
            reader: Box::new(cr),
            writer: Box::new(cw),
            guard: Box::new(()),
        };
        connect(&Params::new(), Credential::Transport(t)).unwrap()
    }

    #[test]
    fn handshake_roots_and_list() {
        let mut s = client();
        assert_eq!(
            s.roots().unwrap(),
            vec![Root {
                name: "/home/u".into(),
                created: None
            }]
        );
        s.ping().unwrap();
        let l = s.list("/home/u", "", None).unwrap();
        let got: Vec<(&str, &str, EntryKind, Option<u64>)> = l
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.key.as_str(), e.kind, e.size))
            .collect();
        assert_eq!(
            got,
            vec![
                ("a.txt", "a.txt", EntryKind::Object, Some(11)),
                ("docs", "docs/", EntryKind::Dir, None),
                ("secret", "secret/", EntryKind::Dir, None),
            ]
        );
        assert!(l.cursor.is_none());
        assert!(s.list("", "docs/", None).unwrap().entries.is_empty());
    }

    #[test]
    fn stat_read_and_errors() {
        let mut s = client();
        let m = s.stat(&ObjRef::new("", "a.txt")).unwrap();
        assert_eq!((m.size, m.modified), (11, Some(9)));
        assert!(
            m.extra
                .iter()
                .any(|(k, v)| k == "Permissions" && v.starts_with("rw-r--r--"))
        );
        let mut out = Vec::new();
        assert_eq!(
            s.read(&ObjRef::new("", "a.txt"), None, &mut out).unwrap(),
            11
        );
        assert_eq!(out, b"hello world");
        let mut out = Vec::new();
        s.read(&ObjRef::new("", "a.txt"), Some(3..8), &mut out)
            .unwrap();
        assert_eq!(out, b"lo wo");
        assert!(matches!(
            s.stat(&ObjRef::new("", "nope")),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            s.delete(&ObjRef::new("", "secret/")),
            Err(StoreError::Denied(_))
        ));
    }

    #[test]
    fn write_mkdir_delete() {
        let mut s = client();
        let data: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
        s.write(
            &ObjRef::new("", "docs/b.bin"),
            &mut data.as_slice(),
            None,
            &PutMeta::default(),
        )
        .unwrap();
        let mut back = Vec::new();
        s.read(
            &ObjRef::new("", "docs/b.bin"),
            Some(0..100_000),
            &mut Vec::new(),
        )
        .unwrap();
        s.copy(&ObjRef::new("", "docs/b.bin"), &ObjRef::new("", "c.bin"))
            .unwrap();
        s.read(&ObjRef::new("", "c.bin"), Some(99_990..100_000), &mut back)
            .unwrap();
        assert_eq!(back, &data[99_990..]);
        s.mkdir(&ObjRef::new("", "new/")).unwrap();
        assert_eq!(
            s.list("", "", None)
                .unwrap()
                .entries
                .iter()
                .filter(|e| e.kind == EntryKind::Dir)
                .count(),
            3
        );
        s.delete(&ObjRef::new("", "c.bin")).unwrap();
        assert!(matches!(
            s.stat(&ObjRef::new("", "c.bin")),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn needs_a_transport() {
        assert!(matches!(
            connect(&Params::new(), Credential::Ambient),
            Err(StoreError::Config(_))
        ));
    }
}
