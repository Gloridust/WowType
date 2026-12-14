use std::{
    cell::OnceCell,
    ffi::{c_char, c_int, c_void, CString},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::{self, NonNull},
};

// Darwin sys/acl.h. The permission mask is acl_permset_mask_t (u_int64_t).
const ACL_TYPE_EXTENDED: c_int = 0x100;
const ACL_FIRST_ENTRY: c_int = 0;
const ACL_NEXT_ENTRY: c_int = -1;
const ACL_EXTENDED_ALLOW: u32 = 1;
const ACL_EXTENDED_DENY: u32 = 2;
const EINVAL: i32 = 22;
const READ_ONLY_PERMISSIONS: u64 =
    (1 << 1) | (1 << 3) | (1 << 7) | (1 << 9) | (1 << 11) | (1 << 20);

extern "C" {
    fn acl_get_link_np(path: *const c_char, acl_type: c_int) -> *mut c_void;
    fn acl_valid(acl: *mut c_void) -> c_int;
    fn acl_get_entry(acl: *mut c_void, position: c_int, entry: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut u32) -> c_int;
    fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> c_int;
    fn acl_get_qualifier(entry: *mut c_void) -> *mut c_void;
    fn acl_free(acl: *mut c_void) -> c_int;
    fn mbr_uid_to_uuid(uid: u32, uuid: *mut u8) -> c_int;
}

struct AclAllocation(NonNull<c_void>);

impl Drop for AclAllocation {
    fn drop(&mut self) {
        // ACL 和授权主体均须用 acl_free 释放。条目指针归 ACL 所有。
        unsafe { acl_free(self.0.as_ptr()) };
    }
}

pub(crate) struct TrustedWriters {
    user: u32,
    user_uuid: OnceCell<Option<[u8; 16]>>,
    root_uuid: OnceCell<Option<[u8; 16]>>,
}

impl TrustedWriters {
    pub(crate) fn new(user: u32) -> Self {
        Self {
            user,
            user_uuid: OnceCell::new(),
            root_uuid: OnceCell::new(),
        }
    }

    fn matches(&self, principal: &[u8; 16]) -> bool {
        // 同一次路径检查复用目录服务结果，当前用户匹配时无需查询 root。
        let user_uuid = self.user_uuid.get_or_init(|| lookup_user_uuid(self.user));
        if user_uuid.as_ref() == Some(principal) {
            return true;
        }
        self.user != 0
            && self.root_uuid.get_or_init(|| lookup_user_uuid(0)).as_ref() == Some(principal)
    }
}

fn lookup_user_uuid(uid: u32) -> Option<[u8; 16]> {
    let mut uuid = [0; 16];
    let status = unsafe { mbr_uid_to_uuid(uid, uuid.as_mut_ptr()) };
    (status == 0).then_some(uuid)
}

fn trusts_writer(entry: *mut c_void, writers: &TrustedWriters) -> bool {
    // Darwin 的授权主体是 16 字节 UUID。只匹配已知用户，组授权不能通过。
    let Some(qualifier) = NonNull::new(unsafe { acl_get_qualifier(entry) }) else {
        return false;
    };
    let qualifier = AclAllocation(qualifier);
    let principal = unsafe { &*qualifier.0.cast::<[u8; 16]>().as_ptr() };
    writers.matches(principal)
}

pub(crate) fn has_trusted_writers(path: &Path, writers: &TrustedWriters) -> io::Result<bool> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    // The directory mode and owner are checked by the caller. Do not follow a symlink here.
    let Some(acl) = NonNull::new(unsafe { acl_get_link_np(name.as_ptr(), ACL_TYPE_EXTENDED) })
    else {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(true)
        } else {
            Err(error)
        };
    };
    let acl = AclAllocation(acl);
    if unsafe { acl_valid(acl.0.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut position = ACL_FIRST_ENTRY;
    loop {
        let mut entry = ptr::null_mut();
        if unsafe { acl_get_entry(acl.0.as_ptr(), position, &mut entry) } != 0 {
            let error = io::Error::last_os_error();
            // Darwin reports EINVAL when iteration reaches the end of a valid ACL.
            return if error.raw_os_error() == Some(EINVAL) {
                Ok(true)
            } else {
                Err(error)
            };
        }
        position = ACL_NEXT_ENTRY;
        let mut tag = 0;
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
            return Err(io::Error::last_os_error());
        }
        match tag {
            ACL_EXTENDED_DENY => {}
            ACL_EXTENDED_ALLOW => {
                let mut mask = 0;
                if unsafe { acl_get_permset_mask_np(entry, &mut mask) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                if mask & !READ_ONLY_PERMISSIONS != 0 && !trusts_writer(entry, writers) {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
}
