//! Two paired devices on the loopback interface, without Windows' clipboard.

mod network;
mod shell;

use crate::link::{self, Copied, Offered};
use crate::object::DataObject;
use crate::read::{names, number};
use crate::wire::{Format, Formats, Hello, MAX_INLINE, Offer, Request, Wanted, parse_listing};
use crate::{Error, Result};
use net::media::Role;
use net::{Connection, Event, Node, Store};
use ring::digest::{Context, SHA256};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;
use windows::Win32::Foundation::{DV_E_FORMATETC, DV_E_TYMED, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STATFLAG_NONAME, STATSTG,
    STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{FILEDESCRIPTORW, IDataObjectAsyncCapability};
use windows::core::Interface;

const BOTH: Hello = Hello {
    sends: true,
    receives: true,
};
const SOON: Duration = Duration::from_secs(10);

/// A temporary folder that goes away again.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "tether-clipboard-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Relaxed)
        );
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    pub fn write(&self, path: &str, content: &[u8]) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(Path::new(r"\\?\").join(&self.0));
    }
}

/// Content that differs everywhere, so that mixed up pieces are noticed.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u8
    };
    (0..len).map(|_| next()).collect()
}

struct Devices {
    viewer: Connection,
    host: Connection,
    _folder: Folder,
    _nodes: [Node; 2],
}

impl Devices {
    async fn new() -> Self {
        Self::through(|address| address).await
    }

    /// `way` gives the address at which the viewer reaches the host's.
    async fn through(way: impl FnOnce(SocketAddr) -> SocketAddr) -> Self {
        let folder = Folder::new();
        let local = SocketAddr::from(([127, 0, 0, 1], 0));
        let node = |name: &str| {
            Node::bind(local, name, Store::open(folder.0.join(name)).unwrap()).unwrap()
        };
        let ((host, mut events), (viewer, _)) = (node("host"), node("viewer"));
        let address = host.address().unwrap();
        let pin = host.show_pin().unwrap();
        viewer.pair(&[address], None, &pin).await.unwrap();
        let session = viewer.connect(&[way(address)], host.id()).await.unwrap();
        loop {
            if let Event::Connected(at_host) = events.recv().await.unwrap() {
                return Self {
                    viewer: session.connection,
                    host: at_host.connection,
                    _folder: folder,
                    _nodes: [host, viewer],
                };
            }
        }
    }

    fn end(&self, role: Role, allow: Hello) -> End {
        let connection = match role {
            Role::Viewer => self.viewer.clone(),
            Role::Host => self.host.clone(),
        };
        let (copies, receiver) = unbounded_channel();
        let (forward, offers) = unbounded_channel();
        let show = move |offered| {
            let _ = forward.send(offered);
        };
        End {
            copies,
            offers,
            link: tokio::spawn(link::run(connection, role, allow, receiver, show)),
        }
    }
}

/// One side, with a pretended clipboard.
struct End {
    copies: UnboundedSender<Copied>,
    offers: UnboundedReceiver<Offered>,
    link: JoinHandle<Result<()>>,
}

impl End {
    fn copy(&self, copied: Copied) {
        self.copies.send(copied).ok().unwrap();
    }

    async fn offer(&mut self) -> Offered {
        timeout(SOON, self.offers.recv()).await.unwrap().unwrap()
    }

    async fn hears_nothing(&mut self) {
        let wait = timeout(Duration::from_millis(200), self.offers.recv());
        assert!(wait.await.is_err(), "an offer arrived");
    }
}

fn copied(formats: &[Format]) -> Copied {
    Copied {
        formats: formats.iter().copied().collect(),
        text: None,
        files: Vec::new(),
        cut: None,
        read: Arc::new(|format| Ok(vec![format as u8; 300_000])),
    }
}

fn text(text: &str) -> Copied {
    Copied {
        text: Some(text.encode_utf16().flat_map(u16::to_le_bytes).collect()),
        ..copied(&[Format::Text])
    }
}

fn files(files: &[PathBuf]) -> Copied {
    Copied {
        files: files.to_vec(),
        ..copied(&[Format::Files])
    }
}

/// Two sides that have met, where the viewer's clipboard was empty.
async fn connected(viewer: Hello, host: Hello) -> (Devices, End, End) {
    let devices = Devices::new().await;
    let viewer = devices.end(Role::Viewer, viewer);
    let host = devices.end(Role::Host, host);
    viewer.copy(copied(&[]));
    (devices, viewer, host)
}

fn wanted(format: u32, index: i32) -> FORMATETC {
    let tymed = if format == names().contents {
        TYMED_ISTREAM
    } else {
        TYMED_HGLOBAL
    };
    FORMATETC {
        cfFormat: format as u16,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: tymed.0 as u32,
    }
}

fn get(object: &IDataObject, format: u32) -> windows::core::Result<Vec<u8>> {
    // SAFETY: a valid request. The memory is locked while it is read, and freed afterwards.
    unsafe {
        let mut medium = object.GetData(&wanted(format, -1))?;
        let block = medium.u.hGlobal;
        let start = GlobalLock(block).cast::<u8>();
        let bytes = std::slice::from_raw_parts(start, GlobalSize(block)).to_vec();
        let _ = GlobalUnlock(block);
        ReleaseStgMedium(&mut medium);
        Ok(bytes)
    }
}

fn stream(object: &IDataObject, index: i32) -> windows::core::Result<IStream> {
    // SAFETY: a valid request, and the result is of the kind that was asked for.
    unsafe {
        let mut medium = object.GetData(&wanted(names().contents, index))?;
        let stream = (*medium.u.pstm).clone().unwrap();
        ReleaseStgMedium(&mut medium);
        Ok(stream)
    }
}

fn read(stream: &IStream, out: &mut [u8]) -> windows::core::Result<usize> {
    let mut len = 0;
    // SAFETY: a valid buffer.
    let result = unsafe { stream.Read(out.as_mut_ptr().cast(), out.len() as u32, Some(&mut len)) };
    result.ok().map(|()| len as usize)
}

fn list(object: &IDataObject) -> windows::core::Result<Vec<FILEDESCRIPTORW>> {
    let bytes = get(object, names().descriptor)?;
    let count = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let (all, _) = bytes[4..].as_chunks::<{ size_of::<FILEDESCRIPTORW>() }>();
    // SAFETY: plain numbers, for which any bytes are valid.
    let one =
        |bytes: &[u8; _]| unsafe { bytes.as_ptr().cast::<FILEDESCRIPTORW>().read_unaligned() };
    Ok(all.iter().take(count).map(one).collect())
}

fn name(file: &FILEDESCRIPTORW) -> String {
    let name = file.cFileName;
    let len = name.iter().position(|c| *c == 0).unwrap();
    String::from_utf16(&name[..len]).unwrap()
}

/// Pastes like Explorer does.
fn paste(object: &IDataObject, into: &Path) -> windows::core::Result<()> {
    let mut chunk = vec![0; 300_000];
    for (index, file) in list(object)?.iter().enumerate() {
        let path = into.join(name(file));
        if file.dwFileAttributes & 16 != 0 {
            fs::create_dir(path).unwrap();
            continue;
        }
        let mut out = File::create_new(path).unwrap();
        let stream = stream(object, index as i32)?;
        loop {
            let len = read(&stream, &mut chunk)?;
            out.write_all(&chunk[..len]).unwrap();
            if len < chunk.len() {
                break;
            }
        }
        let size = u64::from(file.nFileSizeHigh) << 32 | u64::from(file.nFileSizeLow);
        assert_eq!(out.metadata().unwrap().len(), size);
    }
    Ok(())
}

fn hash(path: &Path) -> Vec<u8> {
    let mut file = File::open(path).unwrap();
    let mut context = Context::new(&SHA256);
    let mut chunk = vec![0; 1 << 20];
    loop {
        match file.read(&mut chunk).unwrap() {
            0 => return context.finish().as_ref().to_vec(),
            len => context.update(&chunk[..len]),
        }
    }
}

/// Every path below a folder, with the hash of each file.
fn tree(folder: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut all = Vec::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(next) = waiting.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(folder).unwrap().to_path_buf();
            if path.is_dir() {
                all.push((relative, None));
                waiting.push(path);
            } else {
                all.push((relative, Some(hash(&path))));
            }
        }
    }
    all.sort();
    all
}

fn object(offered: Offered) -> IDataObject {
    DataObject::new(offered).into()
}

#[tokio::test(flavor = "multi_thread")]
async fn text_and_pictures_go_both_ways() {
    let (_devices, mut viewer, mut host) = connected(BOTH, BOTH).await;
    assert!(host.offer().await.offer.formats.is_empty());
    viewer.copy(text("grüße"));
    let offered = host.offer().await;
    host.copy(copied(&[Format::Png, Format::Html]));
    let back = viewer.offer().await;
    spawn_blocking(move || {
        let bytes = get(&object(offered), number(Format::Text)).unwrap();
        let expected = "grüße\0".encode_utf16().flat_map(u16::to_le_bytes);
        assert_eq!(bytes, expected.collect::<Vec<_>>());

        let back = object(back);
        let bytes = get(&back, number(Format::Png)).unwrap();
        assert_eq!(bytes, vec![Format::Png as u8; 300_000]);
        // Not offered, and offered but not fetched as that kind.
        let error = get(&back, number(Format::Dib)).unwrap_err();
        assert_eq!(error.code(), DV_E_FORMATETC);
        let mut as_stream = wanted(number(Format::Png), -1);
        as_stream.tymed = TYMED_ISTREAM.0 as u32;
        // SAFETY: valid requests.
        unsafe {
            assert_eq!(back.QueryGetData(&as_stream), DV_E_TYMED);
            assert_eq!(back.QueryGetData(&wanted(names().ours, -1)), S_OK);
            let all = back.EnumFormatEtc(DATADIR_GET.0 as u32).unwrap();
            let mut some = [FORMATETC::default(); 20];
            let mut count = 0;
            let _ = all.Next(&mut some, Some(&mut count));
            assert_eq!(count, 6, "two formats and four marks");
        }
        // Clipboard managers must leave it alone.
        for mark in [names().exclude, names().history, names().cloud] {
            assert_eq!(get(&back, mark).unwrap()[..4], [0; 4]);
        }
    })
    .await
    .unwrap();
    // Nothing of that came back as a new copy.
    viewer.hears_nothing().await;
    host.hears_nothing().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_arrives_whole() {
    let folder = Folder::new();
    folder.write("from\\Reise\\große Datei.bin", &noise(9_000_001));
    folder.write("from\\Reise\\tief\\tiefer\\leer.txt", b"");
    folder.write("from\\Reise\\tief\\a.txt", b"a");
    fs::create_dir(folder.0.join("from\\Reise\\nichts")).unwrap();
    let single = folder.write("from\\einzeln.txt", &noise(65_536));
    fs::create_dir(folder.0.join("to")).unwrap();

    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[folder.0.join("from\\Reise"), single]));
    let offered = viewer.offer().await;
    let to = folder.0.join("to");
    spawn_blocking(move || {
        let object = object(offered);
        paste(&object, &to).unwrap();
        let effect = get(&object, names().effect).unwrap();
        assert_eq!(effect[..4], 1u32.to_le_bytes());
        let background: IDataObjectAsyncCapability = object.cast().unwrap();
        // SAFETY: plain calls.
        unsafe {
            assert!(background.GetAsyncMode().unwrap().as_bool());
            background.StartOperation(None).unwrap();
            assert!(background.InOperation().unwrap().as_bool());
            background.EndOperation(S_OK, None, 1).unwrap();
            assert!(!background.InOperation().unwrap().as_bool());
        }
    })
    .await
    .unwrap();
    let arrived = tree(&folder.0.join("to"));
    assert_eq!(arrived, tree(&folder.0.join("from")));
    assert_eq!(arrived.len(), 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn cut_files_go_once_the_last_has_arrived() {
    let folder = Folder::new();
    let cut = [
        folder.write("from\\a.bin", &noise(300_000)),
        folder.write("from\\empty", b""),
        folder.write("from\\b.bin", &noise(9)),
    ];
    let (gone, mut goes) = unbounded_channel();
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(Copied {
        cut: Some(Arc::new(move |files: &[PathBuf]| {
            let _ = gone.send(files.to_vec());
        })),
        ..files(&cut)
    });
    let Offered { offer, remote } = viewer.offer().await;
    let fetch = move |wanted| remote.fetch(offer.id, wanted).read_all(1 << 20);
    let (number, entries) = spawn_blocking({
        let fetch = fetch.clone();
        move || parse_listing(&fetch(Wanted::Listing).unwrap()).unwrap()
    })
    .await
    .unwrap();
    let mut whole = (0u32..).zip(&entries).filter(|(_, entry)| entry.size > 0);
    for is_last in [false, true] {
        let index = whole.next().unwrap().0;
        let fetch = fetch.clone();
        let file = Wanted::File {
            listing: number,
            index,
            offset: 0,
        };
        spawn_blocking(move || fetch(file).unwrap()).await.unwrap();
        let wait = timeout(Duration::from_millis(500), goes.recv()).await;
        assert_eq!(wait.is_ok(), is_last);
    }
}

/// `cargo test -p clipboard -- --ignored --nocapture five_gigabytes`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs 10 GB of disk space and a few minutes"]
async fn five_gigabytes() {
    let folder = Folder::new();
    let path = folder.write("from\\large.bin", b"");
    let mut file = File::options().write(true).open(&path).unwrap();
    let piece = noise(1 << 20);
    for index in 0..5 * 1024 + 1 {
        file.write_all(&u64::to_le_bytes(index)).unwrap();
        file.write_all(&piece).unwrap();
    }
    drop(file);
    fs::create_dir(folder.0.join("to")).unwrap();
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[path]));
    let offered = viewer.offer().await;
    let to = folder.0.join("to");
    let start = Instant::now();
    spawn_blocking(move || paste(&object(offered), &to).unwrap())
        .await
        .unwrap();
    let seconds = start.elapsed().as_secs_f64();
    println!("5.4 GB in {seconds:.0} s, {:.0} MB/s", 5374.0 / seconds);
    assert!(tree(&folder.0.join("to")) == tree(&folder.0.join("from")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_can_be_read_from_any_place() {
    let folder = Folder::new();
    let content = noise(500_000);
    let path = folder.write("a", &content);
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[path]));
    let offered = viewer.offer().await;
    spawn_blocking(move || {
        let object = object(offered);
        list(&object).unwrap();
        let stream = stream(&object, 0).unwrap();
        let mut part = vec![0; 1000];
        read(&stream, &mut part).unwrap();
        // SAFETY: valid places for the results.
        unsafe {
            let mut at = 0;
            stream
                .Seek(400_000, STREAM_SEEK_SET, Some(&mut at))
                .unwrap();
            assert_eq!(at, 400_000);
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME).unwrap();
            assert_eq!(stat.cbSize, 500_000);
        }
        read(&stream, &mut part).unwrap();
        assert_eq!(part, content[400_000..401_000]);
        let mut rest = vec![0; 100_000];
        let mut len = 0;
        // SAFETY: a valid buffer.
        let result =
            unsafe { stream.Read(rest.as_mut_ptr().cast(), rest.len() as u32, Some(&mut len)) };
        assert_eq!((result, len), (S_FALSE, 99_000));
        assert_eq!(rest[..99_000], content[401_000..]);
        assert_eq!(read(&stream, &mut rest).unwrap(), 0);
        // SAFETY: valid places for the results.
        unsafe {
            assert!(stream.Seek(-1, STREAM_SEEK_SET, None).is_err());
            assert!(stream.Write([1u8].as_ptr().cast(), 1, None).is_err());
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_what_is_offered_now_is_served() {
    let folder = Folder::new();
    let first = folder.write("first", b"1");
    let second = folder.write("second", b"2");
    folder.write("neighbour", b"secret");
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[first]));
    let Offered { offer, remote } = viewer.offer().await;
    let fetch = |id, wanted| {
        let remote = remote.clone();
        async move {
            let all = spawn_blocking(move || remote.fetch(id, wanted).read_all(1 << 20));
            all.await.unwrap()
        }
    };
    let file = |listing, index| Wanted::File {
        listing,
        index,
        offset: 0,
    };
    // Before a listing was made, there are no files to ask for.
    assert!(matches!(
        fetch(offer.id, file(1, 0)).await,
        Err(Error::Gone)
    ));
    fetch(offer.id, Wanted::Listing).await.unwrap();
    assert_eq!(fetch(offer.id, file(1, 0)).await.unwrap(), b"1");
    for (listing, index) in [(1, 1), (1, u32::MAX), (0, 0), (2, 0)] {
        let result = fetch(offer.id, file(listing, index)).await;
        assert!(matches!(result, Err(Error::Gone)), "{listing} {index}");
    }
    let text = Wanted::Content(Format::Text);
    assert!(matches!(fetch(offer.id, text).await, Err(Error::Gone)));

    host.copy(files(&[second]));
    let new = viewer.offer().await.offer;
    assert_ne!(new.id, offer.id);
    // Nobody can start to paste the old copy, but a paste that has begun may finish.
    let result = fetch(offer.id, Wanted::Listing).await;
    assert!(matches!(result, Err(Error::Gone)));
    assert_eq!(fetch(offer.id, file(1, 0)).await.unwrap(), b"1");
    assert!(matches!(
        fetch(offer.id, file(1, 1)).await,
        Err(Error::Gone)
    ));
    // Nobody has pasted this one yet.
    assert!(matches!(fetch(new.id, file(1, 0)).await, Err(Error::Gone)));
    fetch(new.id, Wanted::Listing).await.unwrap();
    assert_eq!(fetch(new.id, file(1, 0)).await.unwrap(), b"2");

    // A copy on the other side ends it as well.
    viewer.copy(self::text("mine"));
    let mut host = host;
    while host.offer().await.offer.formats.is_empty() {}
    let result = fetch(new.id, Wanted::Listing).await;
    assert!(matches!(result, Err(Error::Gone)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paste_goes_on_when_something_else_is_copied() {
    let folder = Folder::new();
    let large = noise(6_000_000);
    let paths = [folder.write("a", &large), folder.write("b", b"last")];
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&paths));
    let offered = viewer.offer().await;
    let (begun, wait) = std::sync::mpsc::channel();
    let (go_on, may_go_on) = std::sync::mpsc::channel();
    let paste = spawn_blocking(move || {
        let object = object(offered);
        list(&object)?;
        let first = stream(&object, 0)?;
        let mut all = vec![0; 6_000_000];
        read(&first, &mut all[..1000])?;
        begun.send(()).unwrap();
        may_go_on.recv().unwrap();
        read(&first, &mut all[1000..])?;
        let mut last = [0; 4];
        read(&stream(&object, 1)?, &mut last)?;
        windows::core::Result::Ok((all, last))
    });
    spawn_blocking(move || wait.recv().unwrap()).await.unwrap();
    host.copy(text("something else"));
    viewer.offer().await;
    host.copy(copied(&[Format::Png]));
    viewer.offer().await;
    go_on.send(()).unwrap();
    let (all, last) = paste.await.unwrap().unwrap();
    assert!(all == large);
    assert_eq!(&last, b"last");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_listed_anew_for_a_later_paste() {
    let folder = Folder::new();
    let path = folder.write("a", b"old");
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(std::slice::from_ref(&path)));
    let offered = viewer.offer().await;
    // The same files again: a paste that is going on must not be disturbed.
    host.copy(files(&[path]));
    viewer.hears_nothing().await;
    let read_one = |offered: Offered| {
        spawn_blocking(move || {
            let object = object(offered);
            let size = list(&object)?[0].nFileSizeLow;
            let mut out = vec![0; 100];
            let len = read(&stream(&object, 0)?, &mut out)?;
            assert_eq!(len, size as usize);
            out.truncate(len);
            windows::core::Result::Ok(out)
        })
    };
    assert_eq!(read_one(offered.clone()).await.unwrap().unwrap(), b"old");
    folder.write("a", b"much newer");
    assert_eq!(read_one(offered).await.unwrap().unwrap(), b"much newer");
}

/// The host answers to anyone it is paired with, so it must not rely on the viewer's manners.
#[tokio::test(flavor = "multi_thread")]
async fn view_only_lets_nothing_through_to_the_host() {
    let no_sending = Hello {
        sends: false,
        ..BOTH
    };
    let no_receiving = Hello {
        receives: false,
        ..BOTH
    };
    for (viewer, host) in [(no_sending, BOTH), (BOTH, no_receiving)] {
        let (_devices, mut viewer, mut host) = connected(viewer, host).await;
        viewer.copy(text("secret"));
        host.hears_nothing().await;
        // The other way still works, and at once.
        host.copy(text("public"));
        assert!(viewer.offer().await.offer.text.is_some());
    }

    let devices = Devices::new().await;
    let mut host = devices.end(Role::Host, no_receiving);
    let (mut send, _receive) = devices.viewer.open_bi().await.unwrap();
    send.write_all(&BOTH.encode()).await.unwrap();
    let offer = Offer {
        id: 1,
        formats: [Format::Text].into_iter().collect(),
        text: Some(b"a\0".to_vec()),
    }
    .encode();
    send.write_all(&(offer.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(&offer).await.unwrap();
    host.hears_nothing().await;
    assert!(!host.link.is_finished());
}

/// A viewer that sends nothing must not be served what it copied either.
#[tokio::test(flavor = "multi_thread")]
async fn view_only_answers_no_requests() {
    let quiet = Hello {
        sends: false,
        ..BOTH
    };
    let (devices, viewer, _host) = connected(quiet, BOTH).await;
    viewer.copy(text("secret"));
    let (mut send, mut receive) = devices.host.open_bi().await.unwrap();
    let request = Request {
        offer: 1,
        wanted: Wanted::Content(Format::Text),
    };
    send.write_all(&request.encode()).await.unwrap();
    let mut reply = [0; 9];
    let answer = timeout(Duration::from_millis(300), receive.read_exact(&mut reply));
    assert!(answer.await.is_err(), "answered: {reply:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn at_the_start_the_viewers_clipboard_wins() {
    let devices = Devices::new().await;
    let mut viewer = devices.end(Role::Viewer, BOTH);
    let mut host = devices.end(Role::Host, BOTH);
    host.copy(text("host"));
    viewer.copy(text("viewer"));
    assert!(host.offer().await.offer.text.is_some());
    viewer.hears_nothing().await;

    // Unless there is nothing on it.
    let devices = Devices::new().await;
    let mut viewer = devices.end(Role::Viewer, BOTH);
    let host = devices.end(Role::Host, BOTH);
    host.copy(text("host"));
    viewer.hears_nothing().await;
    viewer.copy(copied(&[]));
    assert!(viewer.offer().await.offer.text.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_stops_the_transfer() {
    let folder = Folder::new();
    let path = folder.write("large", &noise(40_000_000));
    let (devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[path]));
    let offered = viewer.offer().await;
    let again = offered.clone();
    spawn_blocking(move || {
        let object = object(offered);
        list(&object).unwrap();
        let stream = stream(&object, 0).unwrap();
        read(&stream, &mut [0; 1000]).unwrap();
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent = devices.host.stats().udp_tx.bytes;
    assert!(sent < 20_000_000, "{sent}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = devices.host.stats().udp_tx.bytes;
    assert!(later - sent < 1_000_000, "{later}");
    // The next one works as if nothing had happened.
    let again = spawn_blocking(move || {
        let object = object(again);
        list(&object)?;
        let mut all = vec![0; 40_000_000];
        read(&stream(&object, 0)?, &mut all)?;
        windows::core::Result::Ok(all)
    });
    assert!(again.await.unwrap().unwrap() == noise(40_000_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_fails_the_paste_at_once() {
    let folder = Folder::new();
    let path = folder.write("large", &noise(40_000_000));
    let (devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(&[path]));
    let offered = viewer.offer().await;
    let (told, started) = std::sync::mpsc::channel();
    let pasting = spawn_blocking(move || {
        let object = object(offered);
        list(&object).unwrap();
        let stream = stream(&object, 0).unwrap();
        let mut chunk = vec![0; 100_000];
        read(&stream, &mut chunk).unwrap();
        told.send(()).unwrap();
        let start = Instant::now();
        let error = loop {
            match read(&stream, &mut chunk) {
                Ok(0) => panic!("a part must not look like the whole file"),
                Ok(_) => {}
                Err(error) => break error,
            }
        };
        assert!(error.code().is_err());
        // Whatever is tried afterwards fails too.
        assert!(read(&stream, &mut chunk).is_err());
        assert!(get(&object, names().descriptor).is_ok(), "known already");
        start.elapsed()
    });
    spawn_blocking(move || started.recv().unwrap())
        .await
        .unwrap();
    devices.host.close(0u32.into(), b"");
    let took = pasting.await.unwrap();
    assert!(took < Duration::from_secs(2), "{took:?}");
    timeout(SOON, viewer.link).await.unwrap().unwrap().ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_peer_gets_nowhere() {
    // An endless message.
    let devices = Devices::new().await;
    let host = devices.end(Role::Host, BOTH);
    let (mut send, _receive) = devices.viewer.open_bi().await.unwrap();
    send.write_all(&BOTH.encode()).await.unwrap();
    send.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
    let ended = timeout(SOON, host.link).await.unwrap().unwrap();
    assert!(matches!(ended, Err(Error::Protocol)), "{ended:?}");

    // Another kind of stream, or another version.
    let devices = Devices::new().await;
    let host = devices.end(Role::Host, BOTH);
    let (mut send, _receive) = devices.viewer.open_bi().await.unwrap();
    send.write_all(b"GET / ").await.unwrap();
    let ended = timeout(SOON, host.link).await.unwrap().unwrap();
    assert!(matches!(ended, Err(Error::Protocol)), "{ended:?}");

    // More than it announced is allowed to be, and less than it promised.
    let devices = Devices::new().await;
    let mut viewer = devices.end(Role::Viewer, BOTH);
    let (mut send, _receive) = devices.host.accept_bi().await.unwrap();
    send.write_all(&BOTH.encode()).await.unwrap();
    let offer = Offer {
        id: 1,
        formats: [Format::Files].into_iter().collect(),
        text: None,
    }
    .encode();
    send.write_all(&(offer.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(&offer).await.unwrap();
    let offered = viewer.offer().await;
    for size in [u64::MAX, 100] {
        let remote = offered.remote.clone();
        let result = spawn_blocking(move || remote.fetch(1, Wanted::Listing).read_all(1 << 20));
        let (mut send, _receive) = devices.host.accept_bi().await.unwrap();
        send.write_all(&crate::wire::Reply(Ok(size)).encode())
            .await
            .unwrap();
        send.write_all(&[0; 50]).await.unwrap();
        send.finish().unwrap();
        assert!(timeout(SOON, result).await.unwrap().unwrap().is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_shrinks_is_an_error() {
    let folder = Folder::new();
    let path = folder.write("a", &noise(30_000_000));
    let (_devices, mut viewer, host) = connected(BOTH, BOTH).await;
    host.copy(files(std::slice::from_ref(&path)));
    let offered = viewer.offer().await;
    spawn_blocking(move || {
        let object = object(offered);
        list(&object).unwrap();
        let stream = stream(&object, 0).unwrap();
        let mut chunk = vec![0; 1000];
        read(&stream, &mut chunk).unwrap();
        let mut file = File::options().write(true).open(path).unwrap();
        file.set_len(1000).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut rest = vec![0; 30_000_000];
        assert!(read(&stream, &mut rest).is_err());
    })
    .await
    .unwrap();
}

#[test]
fn small_text_only_is_sent_at_once() {
    let formats: Formats = [Format::Text].into_iter().collect();
    let offer = |len| {
        let text = Some(vec![0; len]);
        Offer {
            id: 0,
            formats,
            text,
        }
    };
    assert!(offer(MAX_INLINE).encode().len() <= Offer::MAX_LEN);
    assert!(Offer::parse(&offer(MAX_INLINE).encode()).is_ok());
}
