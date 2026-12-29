//! 只读内存映射与定长数组容器（供 `lexstore`、`wordlm`、`nnlm` 共用）。
//!
//! 快照文件采用 8 字节对齐的平铺定长数组格式：Unix（含 Linux / macOS / Android / iOS / 鸿蒙）
//! 上通过 `mmap(PROT_READ, MAP_PRIVATE)` 零拷贝映射，系统可在内存紧张时回收只读页；
//! 非 Unix 平台读入 8 字节对齐的堆内存。

use std::ops::Deref;

/// 一列定长数据：自有的 `Vec`，或指向映射进来的快照（[`Blob`]）里的一段只读内存。
///
/// `Mapped` 指向的内存由持有它的结构体里那个 `Arc<Blob>` 保活，因此包含 `Arr` 的结构体中
/// **`Arr` 字段必须声明在持有 `Blob` 的字段之前**（Rust 按字段声明顺序 drop）。
pub(crate) enum Arr<T: Copy> {
    Owned(Vec<T>),
    Mapped { ptr: *const T, len: usize },
}

// 映射的内存只读、不会被外部修改（快照由写临时文件再原子改名替换），跨线程读安全。
unsafe impl<T: Copy + Send> Send for Arr<T> {}
unsafe impl<T: Copy + Sync> Sync for Arr<T> {}

impl<T: Copy> Default for Arr<T> {
    fn default() -> Self {
        Arr::Owned(Vec::new())
    }
}

impl<T: Copy> From<Vec<T>> for Arr<T> {
    fn from(v: Vec<T>) -> Self {
        Arr::Owned(v)
    }
}

impl<T: Copy> Deref for Arr<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        match self {
            Arr::Owned(v) => v,
            // 安全：ptr 对齐且指向至少 len 个 T，由 Blob::section 检查过；Blob 生命周期长于此列
            Arr::Mapped { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
        }
    }
}

impl<T: Copy> Arr<T> {
    /// 需要修改时转为自有 Vec（写时复制，映射进来的那份保持只读）。
    pub(crate) fn to_mut(&mut self) -> &mut Vec<T> {
        if let Arr::Mapped { .. } = self {
            *self = Arr::Owned(self.to_vec());
        }
        match self {
            Arr::Owned(v) => v,
            Arr::Mapped { .. } => unreachable!(),
        }
    }

    pub(crate) fn push(&mut self, value: T) {
        self.to_mut().push(value);
    }

    /// 占用的堆内存字节数（只读映射计为 0）。
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Arr::Owned(v) => v.capacity() * std::mem::size_of::<T>(),
            Arr::Mapped { .. } => 0,
        }
    }

    /// 收紧容量（构建完成后调用）。
    pub(crate) fn shrink(&mut self) {
        if let Arr::Owned(v) = self {
            v.shrink_to_fit();
        }
    }
}

/// 快照文件内容：Unix 上 `mmap` 只读私有映射，其他平台读入 8 字节对齐的堆内存。
pub(crate) struct Blob {
    ptr: *const u8,
    len: usize,
    #[allow(dead_code)]
    heap: Vec<u64>,
    #[cfg_attr(not(unix), allow(dead_code))]
    mapped: bool,
}

unsafe impl Send for Blob {}
unsafe impl Sync for Blob {}

impl Blob {
    /// 复制一份字节到 8 字节对齐的堆内存（测试或内存字节流解析用）。
    pub(crate) fn from_bytes(data: &[u8]) -> Blob {
        let mut heap = vec![0u64; (data.len() + 7) / 8];
        // 安全：heap 至少有 data.len() 字节
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                heap.as_mut_ptr().cast::<u8>(),
                data.len(),
            );
        }
        Blob {
            ptr: heap.as_ptr().cast::<u8>(),
            len: data.len(),
            heap,
            mapped: false,
        }
    }

    /// 打开快照文件：Unix 上走只读 `mmap`，非 Unix 走对齐堆读取。
    pub(crate) fn open(path: &std::path::Path) -> std::io::Result<Blob> {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let file = std::fs::File::open(path)?;
            let len = usize::try_from(file.metadata()?.len())
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "快照太大"))?;
            if len == 0 {
                return Ok(Blob::from_bytes(&[]));
            }
            // 安全：只读私有映射；文件描述符关闭后映射依然有效
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ,
                    libc::MAP_PRIVATE,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Blob {
                ptr: ptr as *const u8,
                len,
                heap: Vec::new(),
                mapped: true,
            })
        }
        #[cfg(not(unix))]
        {
            Blob::read(path)
        }
    }

    /// 将文件直接读入 8 字节对齐的堆内存（非 Unix 平台使用）。
    #[cfg_attr(unix, allow(dead_code))]
    pub(crate) fn read(path: &std::path::Path) -> std::io::Result<Blob> {
        use std::io::Read;
        let mut file = std::fs::File::open(path)?;
        let len = usize::try_from(file.metadata()?.len())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "快照太大"))?;
        let mut heap = vec![0u64; (len + 7) / 8];
        // 安全：heap 至少 len 字节，u64 任意字节均合法
        let bytes = unsafe { std::slice::from_raw_parts_mut(heap.as_mut_ptr().cast::<u8>(), len) };
        file.read_exact(bytes)?;
        Ok(Blob {
            ptr: heap.as_ptr().cast::<u8>(),
            len,
            heap,
            mapped: false,
        })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // 安全：ptr 指向 len 字节（映射或 heap），存活至 Blob 释放
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// 是否通过操作系统 `mmap` 映射。
    #[allow(dead_code)]
    pub(crate) fn is_mapped(&self) -> bool {
        self.mapped
    }

    /// 将 `[offset, offset + count * size_of::<T>())` 解释为 `T` 的只读数组。越界或未对齐返回 None。
    ///
    /// 仅用于 `u8 / u16 / u32 / f32 / f64` 等任意位模式均合法的 POD 类型。
    pub(crate) fn section<T: Copy>(&self, offset: usize, count: usize) -> Option<Arr<T>> {
        let size = std::mem::size_of::<T>();
        let bytes = count.checked_mul(size)?;
        let end = offset.checked_add(bytes)?;
        if end > self.len || offset % std::mem::align_of::<T>() != 0 {
            return None;
        }
        if count == 0 {
            return Some(Arr::Owned(Vec::new()));
        }
        // 基址为页对齐（mmap）或 8 字节对齐（heap），offset 对齐则地址对齐
        let ptr = unsafe { self.ptr.add(offset) }.cast::<T>();
        if (ptr as usize) % std::mem::align_of::<T>() != 0 {
            return None;
        }
        Some(Arr::Mapped { ptr, len: count })
    }
}

impl Drop for Blob {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.mapped {
            // 安全：ptr/len 来自 mmap 返回值
            unsafe {
                libc::munmap(self.ptr as *mut libc::c_void, self.len);
            }
        }
    }
}
