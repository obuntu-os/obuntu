//! The disks that files are on: what an `NSURL` tells of them, the list that `NSFileManager`
//! has, and how much room there is. Also what an `NSURL` tells of a file that is seldom asked.

use crate::support::*;
use obuntu_abi_darwin::disks::{self, Volume};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

fn yes(b: bool) -> Id {
    send(class("NSNumber"), "numberWithBool:", &[b as usize])
}
fn count(n: u64) -> Id {
    send(class("NSNumber"), "numberWithUnsignedLongLong:", &[n as usize])
}
fn data(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
fn date(seconds: i64, nanos: i64) -> Id {
    objc_autorelease(crate::url_date::nsdate_from_unix_secs(seconds as f64 + nanos as f64 * 1e-9))
}
pub fn folder_url(p: &Path) -> Id {
    send(class("NSURL"), "fileURLWithPath:isDirectory:", &[text(&p.to_string_lossy()) as usize, 1])
}

/// What an address tells by a name, if it is one of those here; nil if it is not known.
pub fn value(path: &str, key: &str) -> Option<Id> {
    let p = Path::new(path);
    if let Some(k) = key.strip_prefix("NSURLVolume").and_then(|k| k.strip_suffix("Key")) {
        return disks::volume_of(p).map(|v| of_volume(&v, k));
    }
    let m = std::fs::symlink_metadata(p).ok()?;
    const BLOCK: u64 = 512;
    let last = || p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Some(match key {
        "NSURLIsVolumeKey" => yes(p.canonicalize().is_ok_and(|p| disks::volume_of(&p).is_some_and(|v| Path::new(&v.mount.at) == p))),
        "NSURLFileAllocatedSizeKey" | "NSURLTotalFileAllocatedSizeKey" => count(m.blocks() * BLOCK),
        "NSURLFileResourceIdentifierKey" => data(&[m.dev().to_le_bytes(), m.ino().to_le_bytes()].concat()),
        "NSURLFileIdentifierKey" => count(m.ino()),
        "NSURLGenerationIdentifierKey" => data(&[m.ctime().to_le_bytes(), m.ctime_nsec().to_le_bytes()].concat()),
        "NSURLLinkCountKey" => count(m.nlink()),
        "NSURLPreferredIOBlockSizeKey" => count(m.blksize()),
        "NSURLContentAccessDateKey" => date(m.atime(), m.atime_nsec()),
        "NSURLAttributeModificationDateKey" => date(m.ctime(), m.ctime_nsec()),
        "NSURLParentDirectoryURLKey" => p.parent().map_or(NIL, folder_url),
        "NSURLCanonicalPathKey" => p.canonicalize().map_or(NIL, |p| text(&p.to_string_lossy())),
        "NSURLIsExecutableKey" => {
            extern "C" {
                fn access(path: *const std::ffi::c_char, how: i32) -> i32;
            }
            const RUN: i32 = 1;
            yes(std::ffi::CString::new(path).is_ok_and(|p| unsafe { access(p.as_ptr(), RUN) } == 0))
        }
        "NSURLIsAliasFileKey" => yes(m.file_type().is_symlink()),
        // Names are shown in full here.
        "NSURLHasHiddenExtensionKey" => yes(false),
        // None is kept in a cloud, nor locked in the way of a Mac.
        "NSURLIsUbiquitousItemKey" | "NSURLIsUserImmutableKey" | "NSURLIsSystemImmutableKey" | "NSURLIsMountTriggerKey" => yes(false),
        "NSURLFileResourceTypeKey" => {
            use std::os::unix::fs::FileTypeExt;
            let t = m.file_type();
            let all = [(t.is_file(), "Regular"), (t.is_dir(), "Directory"), (t.is_symlink(), "SymbolicLink"), (t.is_fifo(), "NamedPipe"), (t.is_char_device(), "CharacterSpecial"), (t.is_block_device(), "BlockSpecial"), (t.is_socket(), "Socket")];
            let kind = all.iter().find(|k| k.0).map_or("Unknown", |k| k.1);
            text(&format!("NSURLFileResourceType{kind}"))
        }
        "NSURLLabelNumberKey" => count(0),
        "NSURLTagNamesKey" => NIL,
        "NSURLEffectiveIconKey" => {
            // A program without windows has no pictures.
            let w = class("NSWorkspace");
            if w.is_null() { NIL } else { send(send(w, "sharedWorkspace", &[]), "iconForFile:", &[text(path) as usize]) }
        }
        "NSURLLocalizedLabelKey" => NIL,
        "NSURLFileContentIdentifierKey" => count(m.ino()),
        "NSURLMayHaveExtendedAttributesKey" => yes(true),
        "NSURLMayShareFileContentKey" | "NSURLIsPurgeableKey" => yes(false),
        "NSURLIsSparseKey" => yes(m.is_file() && m.blocks() * BLOCK < m.len()),
        "NSURLAddedToDirectoryDateKey" => date(m.ctime(), m.ctime_nsec()),
        "NSURLKeysOfUnsetValuesKey" => array(Vec::new()),
        "NSURLFileSecurityKey" => NIL,
        "NSURLLocalizedNameKey" => text(&last()),
        _ => return None,
    })
}
fn of_volume(v: &Volume, k: &str) -> Id {
    let at = Path::new(&v.mount.at);
    let kind = v.mount.kind.as_str();
    let space = |i: usize| disks::space(at).map_or(NIL, |s| count(s[i]));
    let from_windows = matches!(kind, "vfat" | "exfat" | "ntfs" | "ntfs3" | "fuseblk" | "cifs" | "smb3");
    let simple = matches!(kind, "vfat" | "exfat" | "iso9660");
    match k {
        "URL" => folder_url(at),
        "Name" | "LocalizedName" => text(&v.name),
        "TotalCapacity" => space(0),
        "AvailableCapacity" | "AvailableCapacityForImportantUsage" | "AvailableCapacityForOpportunisticUsage" => space(2),
        "ResourceCount" => disks::file_system(at).map_or(NIL, |s| count(s.f_files.saturating_sub(s.f_ffree))),
        "IsRemovable" | "IsEjectable" => yes(v.is_removable()),
        "IsInternal" => v.disk.as_ref().map_or(NIL, |d| yes(d.internal)),
        "IsLocal" => yes(v.is_local()),
        "IsReadOnly" => yes(v.mount.read_only),
        "IsBrowsable" => yes(v.is_shown()),
        "IsAutomounted" => yes(false),
        "IsRootFileSystem" => yes(v.mount.at == "/"),
        "IsEncrypted" => yes(v.disk.as_ref().is_some_and(|d| d.encrypted)),
        "IsJournaling" | "SupportsJournaling" => yes(!simple && v.is_local()),
        "UUIDString" => v.id().map_or(NIL, |id| text(&disks::id_text(id))),
        "Identifier" => data(v.mount.device.as_bytes()),
        "LocalizedFormatDescription" => text(v.type_name()),
        "TypeName" => text(obuntu_abi_darwin::disks::kind_name(kind)),
        "Subtype" => count(0),
        "MountFromLocation" => text(&v.mount.from),
        "MaximumFileSize" => count(if kind == "vfat" { u32::MAX as u64 } else { i64::MAX as u64 }),
        "CreationDate" => NIL,
        "SupportsCaseSensitiveNames" => yes(!from_windows),
        "SupportsCasePreservedNames" | "SupportsRenaming" | "SupportsVolumeSizes" | "SupportsAdvisoryFileLocking" => yes(true),
        "SupportsHardLinks" | "SupportsSymbolicLinks" | "SupportsPersistentIDs" | "SupportsExtendedSecurity" | "SupportsSparseFiles" | "SupportsZeroRuns" | "SupportsRootDirectoryDates" => yes(!simple),
        "SupportsFileCloning" => yes(matches!(kind, "btrfs" | "xfs" | "bcachefs")),
        "SupportsCompression" => yes(matches!(kind, "btrfs" | "ntfs3")),
        "SupportsSwapRenaming" | "SupportsExclusiveRenaming" => yes(!from_windows),
        "SupportsImmutableFiles" | "SupportsAccessPermissions" | "SupportsFileProtection" => yes(!from_windows && k == "SupportsAccessPermissions"),
        _ => NIL,
    }
}

extern "C-unwind" fn mounted(_: Id, _: Sel, _keys: Id, options: usize) -> Id {
    const NOT_HIDDEN: usize = 2;
    let shown = disks::volumes().into_iter().filter(|v| options & NOT_HIDDEN == 0 || v.is_shown());
    array(shown.map(|v| folder_url(Path::new(&v.mount.at))).collect())
}
extern "C-unwind" fn room(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    let p = string(path).unwrap_or_default();
    let Some(s) = disks::file_system(Path::new(&p)) else {
        if !error.is_null() {
            const NOT_THERE: usize = 260;
            let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text(&p) as usize, text("NSFilePath") as usize]);
            unsafe { *error = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, NOT_THERE, info as usize]) };
        }
        return NIL;
    };
    let block = s.f_bsize as u64;
    let device = std::fs::metadata(&p).map_or(0, |m| m.dev());
    let all = [("NSFileSystemSize", s.f_blocks * block), ("NSFileSystemFreeSize", s.f_bavail * block), ("NSFileSystemNodes", s.f_files), ("NSFileSystemFreeNodes", s.f_ffree), ("NSFileSystemNumber", device)];
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, n) in all {
        send(d, "setObject:forKey:", &[count(n) as usize, text(k) as usize]);
    }
    d
}
/// Core Foundation's way to ask: what it gives is the caller's, and a file has to be there.
extern "C" fn property(url: Id, key: Id, out: *mut Id, error: *mut Id) -> bool {
    pooled(|| {
        let mut e = NIL;
        let mut v = NIL;
        let there = asks(url, "checkResourceIsReachableAndReturnError:", &[&raw mut e as usize]) && asks(url, "getResourceValue:forKey:error:", &[&raw mut v as usize, key as usize, &raw mut e as usize]);
        unsafe {
            if !out.is_null() {
                *out = objc_retain(v);
            }
            if !error.is_null() {
                *error = if there { NIL } else { objc_retain(e) };
            }
        }
        there
    })
}

pub fn register() {
    for (s, f) in [("mountedVolumeURLsIncludingResourceValuesForKeys:options:", mounted as P), ("attributesOfFileSystemForPath:error:", room as P)] {
        crate::payload::override_method(class("NSFileManager") as *mut _, s, f);
    }
}
pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_CFURLCopyResourcePropertyForKey", property as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_tells_of_its_disk() {
        crate::init_foundation_classes();
        let f = std::env::temp_dir().join(format!("volume-{}", std::process::id()));
        std::fs::write(&f, b"abc").unwrap();
        pooled(|| {
            let url = send(class("NSURL"), "fileURLWithPath:", &[text(&f.to_string_lossy()) as usize]);
            let get = |u: Id, k: &str| {
                let mut v = NIL;
                assert!(asks(u, "getResourceValue:forKey:error:", &[&raw mut v as usize, text(k) as usize, 0]), "{k}");
                v
            };
            let of = get(url, "NSURLVolumeURLKey");
            assert!(asks(get(of, "NSURLIsVolumeKey"), "boolValue", &[]) && !asks(get(url, "NSURLIsVolumeKey"), "boolValue", &[]));
            let number = |v: Id| send(v, "unsignedLongLongValue", &[]) as u64;
            assert!(number(get(url, "NSURLVolumeTotalCapacityKey")) >= number(get(url, "NSURLVolumeAvailableCapacityKey")));
            assert!(asks(get(url, "NSURLVolumeIdentifierKey"), "isEqual:", &[get(of, "NSURLVolumeIdentifierKey") as usize]));
            assert_eq!(string(get(url, "NSURLFileResourceTypeKey")).as_deref(), Some("NSURLFileResourceTypeRegular"));
            assert_eq!(number(get(url, "NSURLLinkCountKey")), 1);
            let m = send(class("NSFileManager"), "defaultManager", &[]);
            let all = list(send(m, "mountedVolumeURLsIncludingResourceValuesForKeys:options:", &[0, 2]));
            assert!(all.iter().any(|u| string(send(*u, "path", &[])).as_deref() == Some("/")));
            let a = send(m, "attributesOfFileSystemForPath:error:", &[text("/") as usize, 0]);
            assert!(number(send(a, "objectForKey:", &[text("NSFileSystemSize") as usize])) > 0);
            let mut e = NIL;
            assert!(send(m, "attributesOfFileSystemForPath:error:", &[text("/no/where") as usize, &raw mut e as usize]).is_null() && !e.is_null());
            let (mut v, mut e) = (NIL, NIL);
            assert!(property(url, text("NSURLFileSizeKey"), &mut v, &mut e) && number(v) == 3 && e.is_null());
            objc_release(v);
            std::fs::remove_file(&f).unwrap();
            assert!(!property(url, text("NSURLFileSizeKey"), &mut v, &mut e) && v.is_null() && !e.is_null());
            objc_release(e);
        });
    }
    use obuntu_abi_objc::dispatch::objc_release;
}
