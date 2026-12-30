//! Only newly-created, disposable fixture roots. No caller path, mirror,
//! migration, credential, elevated ACL operation or production writer.
//! Handle checks are cooperating-writer and bounded local evidence, not a
//! same-user/administrator filesystem sandbox.
use super::{random_id, StoreIdentity};
use anyhow::{ensure, Result};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

const LEAF: &str = "candidate.redb";
pub(super) struct FixtureRoot {
    _temp: tempfile::TempDir,
    path: PathBuf,
    root: File,
    database: File,
    pub(super) identity: StoreIdentity,
}
impl FixtureRoot {
    pub(super) fn new() -> Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix("radar-managed-candidate-")
            .tempdir()?;
        let parent = temp.path().canonicalize()?;
        let path = parent.join("private-fixture");
        create_private_dir(&path)?;
        let root = directory(&path)?;
        let root_id = identity(&root, true)?;
        let db_path = path.join(LEAF);
        let database = regular(&db_path, true)?;
        let db_id = identity(&database, false)?;
        let this = Self {
            _temp: temp,
            path,
            root,
            database,
            identity: StoreIdentity {
                fixture: random_id()?,
                root: root_id,
                database: db_id,
            },
        };
        this.verify()?;
        Ok(this)
    }
    pub(super) fn database_handle(&self) -> Result<File> {
        self.verify()?;
        Ok(self.database.try_clone()?)
    }
    pub(super) fn verify(&self) -> Result<()> {
        ensure!(
            self.path.canonicalize()? == self.path,
            "fixture root path changed"
        );
        let named = directory(&self.path)?;
        ensure!(
            identity(&named, true)? == self.identity.root
                && identity(&self.root, true)? == self.identity.root,
            "fixture directory identity changed"
        );
        let db_path = self.path.join(LEAF);
        ensure!(
            db_path.canonicalize()? == db_path,
            "fixture database path changed"
        );
        let named = regular(&db_path, false)?;
        ensure!(
            identity(&named, false)? == self.identity.database
                && identity(&self.database, false)? == self.identity.database,
            "fixture database identity changed"
        );
        Ok(())
    }
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}
fn link_like(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
fn directory(path: &Path) -> Result<File> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && !link_like(&m),
        "fixture root linked or invalid"
    );
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x0220_0000);
    }
    let file = o.open(path)?;
    ensure!(
        file.metadata()?.is_dir() && !link_like(&file.metadata()?),
        "fixture root replaced"
    );
    Ok(file)
}
fn regular(path: &Path, create: bool) -> Result<File> {
    #[cfg(windows)]
    if create {
        return windows::create_private_file(path, false);
    }
    if !create {
        let m = fs::symlink_metadata(path)?;
        ensure!(
            m.is_file() && !link_like(&m),
            "fixture DB linked or invalid"
        );
    }
    let mut o = OpenOptions::new();
    o.read(true).write(true).create_new(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x0020_0000);
    }
    let file = o.open(path)?;
    ensure!(
        file.metadata()?.is_file() && !link_like(&file.metadata()?),
        "fixture DB replaced"
    );
    Ok(file)
}
#[cfg(unix)]
fn create_private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
#[cfg(unix)]
fn identity(file: &File, dir: bool) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    ensure!(
        !link_like(&m)
            && m.uid() == nix::unistd::geteuid().as_raw()
            && if dir {
                m.is_dir() && m.mode() & 0o777 == 0o700
            } else {
                m.is_file() && m.nlink() == 1 && m.mode() & 0o777 == 0o600
            },
        "fixture owner, mode, link or type unverified"
    );
    Ok(format!("{:016x}:{:016x}", m.dev(), m.ino()))
}
#[cfg(windows)]
use windows::{create_private_dir, identity};
#[cfg(not(any(unix, windows)))]
fn create_private_dir(_path: &Path) -> Result<()> {
    anyhow::bail!("unsupported fixture platform")
}
#[cfg(not(any(unix, windows)))]
fn identity(_file: &File, _dir: bool) -> Result<String> {
    anyhow::bail!("unsupported fixture platform")
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE},
        Security::{
            AclSizeInformation,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SE_FILE_OBJECT,
            },
            EqualSid, GetAce, GetAclInformation, GetLengthSid, GetSecurityDescriptorControl,
            GetTokenInformation, IsValidSid, IsWellKnownSid, TokenUser, WinLocalSystemSid,
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, TOKEN_QUERY,
            TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateDirectoryW, FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx,
            FILE_ALL_ACCESS, FILE_ID_INFO, FILE_STANDARD_INFO,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    // Vec<usize> gives the token buffer sufficient alignment for TOKEN_USER.
    struct Owner {
        buffer: Vec<usize>,
    }
    impl Owner {
        fn current() -> Result<Self> {
            let mut token = null_mut();
            ensure!(
                unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0,
                "fixture owner token unavailable"
            );
            let token = OwnedHandle(token);
            let mut length = 0;
            unsafe {
                GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut length);
            }
            ensure!(
                length >= std::mem::size_of::<TOKEN_USER>() as u32 && length <= 65536,
                "invalid owner token size"
            );
            let mut buffer = vec![0usize; (length as usize).div_ceil(std::mem::size_of::<usize>())];
            ensure!(
                unsafe {
                    GetTokenInformation(
                        token.0,
                        TokenUser,
                        buffer.as_mut_ptr().cast(),
                        length,
                        &mut length,
                    )
                } != 0,
                "fixture owner token read failed"
            );
            let this = Self { buffer };
            ensure!(unsafe { IsValidSid(this.sid()) } != 0, "invalid owner SID");
            Ok(this)
        }
        fn sid(&self) -> *mut c_void {
            unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
        fn text(&self) -> Result<String> {
            let mut value = null_mut();
            ensure!(
                unsafe { ConvertSidToStringSidW(self.sid(), &mut value) } != 0,
                "owner SID unavailable"
            );
            let _owned = Local(value.cast());
            let mut len = 0usize;
            while len < 256 && unsafe { *value.add(len) } != 0 {
                len += 1;
            }
            ensure!(len < 256, "owner SID length invalid");
            Ok(String::from_utf16(unsafe {
                std::slice::from_raw_parts(value, len)
            })?)
        }
    }
    pub(super) fn create_private_dir(path: &Path) -> Result<()> {
        let owner = Owner::current()?.text()?;
        let sddl = format!("O:{owner}D:P(A;OICI;FA;;;{owner})(A;OICI;FA;;;SY)");
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut desc = null_mut();
        ensure!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    1,
                    &mut desc,
                    null_mut(),
                )
            } != 0,
            "fixture private DACL creation failed"
        );
        let _owned = Local(desc);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        ensure!(
            unsafe { CreateDirectoryW(path.as_ptr(), &attrs) } != 0,
            "fixture private root creation failed: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    }
    fn verify_acl(file: &File) -> Result<()> {
        let owner = Owner::current()?;
        let mut sid = null_mut();
        let mut acl: *mut ACL = null_mut();
        let mut descriptor = null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut sid,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        let _owned = Local(descriptor);
        ensure!(
            status == 0
                && !sid.is_null()
                && !acl.is_null()
                && !descriptor.is_null()
                && unsafe { IsValidSid(sid) } != 0
                && unsafe { EqualSid(owner.sid(), sid) } != 0,
            "fixture DACL/owner unverified"
        );
        let mut control = 0u16;
        let mut revision = 0u32;
        ensure!(
            unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } != 0
                && control & SE_DACL_PROTECTED != 0,
            "fixture DACL is not protected"
        );
        let mut details = ACL_SIZE_INFORMATION::default();
        ensure!(
            unsafe {
                GetAclInformation(
                    acl,
                    (&mut details as *mut ACL_SIZE_INFORMATION).cast(),
                    std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
            } != 0
                && details.AceCount > 0
                && details.AceCount <= 8,
            "fixture DACL unsupported"
        );
        let mut owner_full = false;
        for i in 0..details.AceCount {
            let mut ace = null_mut();
            ensure!(
                unsafe { GetAce(acl, i, &mut ace) } != 0 && !ace.is_null(),
                "fixture DACL ACE unavailable"
            );
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            // ACCESS_ALLOWED_ACE_TYPE=0; reject all unexpected/conditional ACEs.
            ensure!(
                header.AceType == 0
                    && usize::from(header.AceSize) >= std::mem::size_of::<ACCESS_ALLOWED_ACE>(),
                "fixture DACL ACE unsupported"
            );
            let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = (&allowed.SidStart as *const u32).cast_mut().cast();
            ensure!(
                unsafe { IsValidSid(sid) } != 0
                    && (std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)
                        + unsafe { GetLengthSid(sid) } as usize)
                        <= usize::from(header.AceSize),
                "fixture DACL SID invalid"
            );
            let is_owner = unsafe { EqualSid(owner.sid(), sid) } != 0;
            ensure!(
                is_owner || unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0,
                "fixture DACL allows unexpected principal"
            );
            if is_owner
                && allowed.Mask & FILE_ALL_ACCESS == FILE_ALL_ACCESS
                && header.AceFlags & 8 == 0
            {
                owner_full = true;
            }
        }
        ensure!(owner_full, "fixture owner full access unverified");
        Ok(())
    }
    pub(super) fn create_private_file(path: &Path, permissive_test: bool) -> Result<File> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let owner = Owner::current()?.text()?;
        let other = if permissive_test { "WD" } else { "SY" };
        let sddl = format!("O:{owner}D:P(A;;FA;;;{owner})(A;;FA;;;{other})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut desc = null_mut();
        ensure!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    1,
                    &mut desc,
                    null_mut(),
                )
            } != 0,
            "fixture file DACL setup failed"
        );
        let _owned = Local(desc);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        ensure!(
            h != INVALID_HANDLE_VALUE,
            "fixture private file creation failed: {}",
            std::io::Error::last_os_error()
        );
        Ok(unsafe { File::from_raw_handle(h) })
    }
    pub(super) fn test_permissive_acl_rejected(root: &Path) -> Result<()> {
        let target = root.join("permissive-fixture-only");
        let file = create_private_file(&target, true)?;
        ensure!(
            identity(&file, false).is_err(),
            "permissive fixture ACL accepted"
        );
        drop(file);
        fs::remove_file(target)?;
        Ok(())
    }

    pub(super) fn identity(file: &File, dir: bool) -> Result<String> {
        let m = file.metadata()?;
        ensure!(
            !link_like(&m) && if dir { m.is_dir() } else { m.is_file() },
            "fixture type/reparse mismatch"
        );
        let mut id = FILE_ID_INFO::default();
        ensure!(
            unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileIdInfo,
                    (&mut id as *mut FILE_ID_INFO).cast(),
                    std::mem::size_of::<FILE_ID_INFO>() as u32,
                )
            } != 0,
            "fixture file identity unavailable"
        );
        let number = u128::from_le_bytes(id.FileId.Identifier);
        ensure!(number != 0, "fixture file ID invalid");
        let mut standard = FILE_STANDARD_INFO::default();
        ensure!(
            unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileStandardInfo,
                    (&mut standard as *mut FILE_STANDARD_INFO).cast(),
                    std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
                )
            } != 0
                && !standard.DeletePending
                && standard.Directory == dir
                && (dir || standard.NumberOfLinks == 1),
            "fixture link/identity invalid"
        );
        verify_acl(file)?;
        Ok(format!("{:016x}:{:032x}", id.VolumeSerialNumber, number))
    }
}

pub(super) fn test_directory_rejected(path: &Path) -> bool {
    directory(path).is_err()
}
#[cfg(windows)]
pub(super) fn test_permissive_acl_rejected(root: &Path) -> Result<()> {
    windows::test_permissive_acl_rejected(root)
}
