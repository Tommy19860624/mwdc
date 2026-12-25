use serde::{Deserialize, Serialize};

/// 扫描范围配置。一个范围可以是一个磁盘，也可以是一个普通文件夹。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanRoot {
    pub path: String,
    pub enabled: bool,
    pub last_scan_time: Option<String>,
    /// manual = 用户手动选择的目录；auto = 软件来源等自动挂载的范围
    #[serde(default = "default_origin")]
    pub origin: String,
}

fn default_origin() -> String {
    "manual".to_string()
}

/// 文件/文件夹索引项，前端卡片、网格、树共用同一结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileItem {
    pub id: i64,
    pub file_name: String,
    pub extension: String,
    pub current_path: String,
    pub parent_path: String,
    pub file_size: i64,
    pub create_time: Option<String>,
    pub update_time: Option<String>,
    pub access_time: Option<String>,
    pub file_type: String,
    pub is_directory: bool,
    pub drive: String,
}

/// 右侧详情栏使用的完整信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDetail {
    pub id: i64,
    pub file_name: String,
    pub extension: String,
    pub current_path: String,
    pub original_path: String,
    pub parent_path: String,
    pub drive: String,
    pub file_size: i64,
    pub create_time: Option<String>,
    pub update_time: Option<String>,
    pub access_time: Option<String>,
    pub file_type: String,
    pub is_directory: bool,
    pub source_type: String,
    pub source_id: Option<String>,
    pub status: String,
    pub scan_time: Option<String>,
    pub categories: Vec<CategoryRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub description: String,
    pub color: String,
    pub sort_order: i64,
    pub move_files: bool,
    pub target_path: Option<String>,
    pub file_count: i64,
    /// 是否设了访问密码：只暴露"有没有"，绝不把哈希传给前端
    pub has_password: bool,
}

/// 左侧目录树节点，按需加载子目录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeNode {
    pub path: String,
    pub name: String,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: i64,
    pub size: i64,
}

/// 扫描任务对外状态，前端与托盘共用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanStatus {
    pub status: String,
    pub label: String,
    pub message: String,
    pub progress: u8,
    pub processed: i64,
    pub folders: i64,
    pub written: i64,
    pub errors: i64,
    pub root: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl Default for ScanStatus {
    fn default() -> Self {
        ScanStatus {
            status: "idle".into(),
            label: "未开始扫描".into(),
            message: "请选择扫描范围".into(),
            progress: 0,
            processed: 0,
            folders: 0,
            written: 0,
            errors: 0,
            root: String::new(),
            started_at: None,
            finished_at: None,
        }
    }
}

/// 单个扫描根自己的扫描状态：每个根各存一份，互不影响（设计文档 7.2.3）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootScanState {
    /// running / done / error
    pub status: String,
    pub message: String,
    pub files: i64,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl Default for RootScanState {
    fn default() -> Self {
        RootScanState {
            status: "idle".into(),
            message: String::new(),
            files: 0,
            started_at: None,
            finished_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexCounts {
    pub files: i64,
    pub folders: i64,
    pub size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    pub name: String,
    pub label: String,
    pub path: String,
}
