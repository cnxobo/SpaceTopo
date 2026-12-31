use bitflags::bitflags;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const NONE: NodeId = NodeId(u32::MAX);
    pub const ROOT: NodeId = NodeId(0);

    #[inline]
    pub fn is_none(self) -> bool {
        self.0 == u32::MAX
    }

    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct NodeFlags: u16 {
        const IS_DIR              = 1 << 0;
        const IS_HIDDEN           = 1 << 1;
        const IS_SYSTEM           = 1 << 2;
        const IS_SPARSE           = 1 << 3;
        const IS_COMPRESSED       = 1 << 4;
        const IS_REPARSE_POINT    = 1 << 5;
        const IS_HARDLINK_PRIMARY = 1 << 6;
        const IS_HARDLINK_ALIAS   = 1 << 7;
        const IS_VIRTUAL_SYSTEM   = 1 << 8;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FileCategory {
    Directory = 0,
    Video = 1,
    Audio = 2,
    Image = 3,
    Archive = 4,
    Code = 5,
    Document = 6,
    Executable = 7,
    CacheLog = 8,
    System = 9,
    Other = 10,
}

impl FileCategory {
    pub fn from_extension(ext: &str) -> Self {
        match ext {
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "m2ts" => {
                Self::Video
            }
            "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" | "opus" => Self::Audio,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tiff" | "tif"
            | "psd" | "heic" | "raw" | "cr2" | "nef" | "dng" => Self::Image,
            "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" | "iso" | "dmg" | "vhd"
            | "vhdx" | "vmdk" | "wim" | "cab" => Self::Archive,
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "cpp" | "cc" | "h" | "hpp"
            | "cs" | "java" | "kt" | "swift" | "rb" | "php" | "html" | "css" | "scss" | "json"
            | "toml" | "yaml" | "yml" | "xml" | "sql" | "sh" | "ps1" | "bat" | "md" => Self::Code,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "epub"
            | "csv" => Self::Document,
            "exe" | "dll" | "sys" | "msi" | "app" | "dylib" | "so" | "lib" | "o" | "obj"
            | "pdb" | "wasm" => Self::Executable,
            "log" | "tmp" | "temp" | "cache" | "bak" | "old" | "dmp" | "etl" | "swp" => {
                Self::CacheLog
            }
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "目录",
            Self::Video => "视频",
            Self::Audio => "音频",
            Self::Image => "图片",
            Self::Archive => "压缩/镜像",
            Self::Code => "代码",
            Self::Document => "文档",
            Self::Executable => "程序/库",
            Self::CacheLog => "缓存/日志",
            Self::System => "系统保留",
            Self::Other => "其他",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeMode {
    Allocated,
    Logical,
}

#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub parent: NodeId,
    pub children_start: u32,
    pub children_len: u32,
    pub name_offset: u32,
    pub name_len: u16,
    pub ext_id: u16,
    pub flags: NodeFlags,
    pub category: FileCategory,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub file_count: u32,
    pub dir_count: u32,
    pub modified_ts: i64,
    pub mft_record: u64,
}

impl Node {
    #[inline]
    pub fn is_dir(&self) -> bool {
        self.flags.contains(NodeFlags::IS_DIR)
    }

    #[inline]
    pub fn size(&self, mode: SizeMode) -> u64 {
        match mode {
            SizeMode::Allocated => self.allocated_size,
            SizeMode::Logical => self.logical_size,
        }
    }
}
