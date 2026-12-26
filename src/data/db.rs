use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use crate::models::*;

pub fn connect(path: &str) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

thread_local! {
    /// 每个线程按库路径缓存一条连接：列表刷新、计数、树展开这些热路径以前是
    /// "每次调用都 open 一次 SQLite + 跑 4 条 PRAGMA"，一屏刷新能开几十次连接。
    /// WAL 允许多连接并存，这里只给**只读热路径**用，写操作仍然走 connect() 独立连接。
    /// 用 Rc 持有：取用时先 clone 出来、立刻释放借用，闭包里再调用别的 with_conn 也不会重入 panic。
    static CONN_CACHE: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<Connection>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 复用本线程的连接执行一段只读查询。
pub fn with_conn<T>(
    path: &str,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let conn = CONN_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(existing) = map.get(path) {
            return Ok::<std::rc::Rc<Connection>, String>(existing.clone());
        }
        let fresh = std::rc::Rc::new(connect(path)?);
        map.insert(path.to_string(), fresh.clone());
        Ok(fresh)
    })?;
    f(&conn)
}

/// 写完库之后让本线程缓存失效，避免读到旧快照（写路径分散在各处，统一在关键写入后调用）。
pub fn drop_thread_conn() {
    CONN_CACHE.with(|cache| cache.borrow_mut().clear());
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let sql = format!("PRAGMA table_info({})", table);
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            for row in rows.flatten() {
                cols.push(row.to_lowercase());
            }
        }
    }
    cols
}

/// 老库升级：缺列就补列，不重建表、不丢数据。
fn add_column(conn: &Connection, table: &str, column: &str, ddl: &str) {
    let cols = table_columns(conn, table);
    if !cols.contains(&column.to_lowercase()) {
        let sql = format!("ALTER TABLE {} ADD COLUMN {} {}", table, column, ddl);
        let _ = conn.execute(&sql, []);
    }
}

fn esc_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// 生成"该目录下的所有子项"的 LIKE 模式，配合 `ESCAPE '\'` 使用。
/// 注意顺序：先把结尾的 `\` 拼成前缀再转义，最后才加 `%` 通配符。
/// 直接写成 `format!("{}\\%", esc_like(..))` 会让末尾那个 `\` 变成 `%` 的转义符，
/// 变成"字面百分号"，导致整条 LIKE 永远不命中（移除扫描范围删不掉索引就是这个原因）。
fn like_prefix(dir: &str) -> String {
    let with_sep = format!("{}\\", dir.trim_end_matches('\\'));
    format!("{}%", esc_like(&with_sep))
}

fn now_string() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 显示层过滤：这些类型不进任何列表。只影响查询，不动索引（设计文档 6.7.1）。
static EXCLUDED_TYPES: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

pub fn set_excluded_types(types: Vec<String>) {
    if let Ok(mut guard) = EXCLUDED_TYPES.write() {
        *guard = types;
    }
}

/// 把“过滤类型”拼进 where：alias 为空表示单表查询，非空表示带表别名（如 f）
/// 被单独关掉的扩展名（扁平小写），查询时同样要排除（设计文档 6.7）。
static EXCLUDED_EXTS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

pub fn set_excluded_exts(exts: Vec<String>) {
    if let Ok(mut guard) = EXCLUDED_EXTS.write() {
        *guard = exts;
    }
}

fn excluded_exts_where(where_sql: &mut String, args: &mut Vec<Value>, alias: &str) {
    let list = match EXCLUDED_EXTS.read() {
        Ok(guard) => guard.clone(),
        Err(_) => Vec::new(),
    };
    if list.is_empty() {
        return;
    }
    // 只按扩展名精确排除：一个后缀关掉不影响同类里的其它后缀（设计文档 6.7）。
    // 不能用 CurrentPath NOT LIKE '%.ext'：路径里的 _ 在 LIKE 里是通配符，会误伤 x_t 这类后缀。
    let col = if alias.is_empty() {
        "Extension".to_string()
    } else {
        format!("{}.Extension", alias)
    };
    let marks = vec!["?"; list.len()].join(",");
    where_sql.push_str(&format!(" AND lower({}) NOT IN ({})", col, marks));
    for ext in list {
        args.push(Value::Text(ext.to_ascii_lowercase()));
    }
}

fn excluded_where(where_sql: &mut String, args: &mut Vec<Value>, alias: &str) {
    // 后缀级排除与整类过滤是两件独立的事：这里必须先无条件按后缀排除，
    // 否则整类过滤为空时会提前 return，把单个后缀的排除一起漏掉（设计文档 6.7.1）。
    excluded_exts_where(where_sql, args, alias);
    let list = match EXCLUDED_TYPES.read() {
        Ok(guard) => guard.clone(),
        Err(_) => Vec::new(),
    };
    if list.is_empty() {
        return;
    }
    let col = if alias.is_empty() {
        "FileType".to_string()
    } else {
        format!("{}.FileType", alias)
    };
    let marks = vec!["?"; list.len()].join(",");
    where_sql.push_str(&format!(" AND {} NOT IN ({})", col, marks));
    for t in list {
        args.push(Value::Text(t));
    }
}

fn kind_types(kind: &str) -> Vec<&'static str> {
    match kind {
        "image" => vec!["image"],
        "video" => vec!["video"],
        "audio" => vec!["audio"],
        "document" => vec!["word", "excel", "powerpoint", "pdf", "document"],
        "archive" => vec!["archive"],
        "program" => vec!["program"],
        "code" => vec!["code"],
        "data" => vec!["data"],
        // 单一类型：界面上「文档 / 表格 / 演示 / PDF」是四个独立入口，各自只查自己那一类
        "word" => vec!["word"],
        "excel" => vec!["excel"],
        "powerpoint" => vec!["powerpoint"],
        "pdf" => vec!["pdf"],
        _ => vec![],
    }
}

const FILE_COLUMNS: &str = "Id, FileName, Extension, CurrentPath, COALESCE(ParentPath,''), FileSize, CreateTime, UpdateTime, AccessTime, FileType, IsDirectory, COALESCE(Drive,'')";

fn row_to_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileItem> {
    Ok(FileItem {
        id: r.get(0)?,
        file_name: r.get(1)?,
        extension: r.get(2)?,
        current_path: r.get(3)?,
        parent_path: r.get(4)?,
        file_size: r.get(5)?,
        create_time: r.get(6)?,
        update_time: r.get(7)?,
        access_time: r.get(8)?,
        file_type: r.get(9)?,
        is_directory: r.get::<_, i64>(10)? != 0,
        drive: r.get(11)?,
    })
}

pub fn initialize(path: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute_batch(
        r#"
      CREATE TABLE IF NOT EXISTS Scan_Root (
        Path TEXT PRIMARY KEY NOT NULL,
        Enabled INTEGER NOT NULL DEFAULT 1,
        CreatedAt TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        LastScanTime TEXT,
        Origin TEXT NOT NULL DEFAULT 'manual'
      );
      CREATE TABLE IF NOT EXISTS File_Index (
        Id INTEGER PRIMARY KEY AUTOINCREMENT,
        FileName TEXT NOT NULL,
        Extension TEXT NOT NULL DEFAULT '',
        OriginalPath TEXT NOT NULL,
        CurrentPath TEXT NOT NULL UNIQUE,
        FileSize INTEGER NOT NULL DEFAULT 0,
        CreateTime TEXT,
        UpdateTime TEXT,
        AccessTime TEXT,
        FileType TEXT NOT NULL DEFAULT 'other',
        IsDirectory INTEGER NOT NULL DEFAULT 0,
        ParentPath TEXT,
        ParentId INTEGER,
        Drive TEXT,
        SourceType TEXT NOT NULL DEFAULT 'path',
        SourceId TEXT,
        FileIdentity TEXT,
        Status TEXT NOT NULL DEFAULT 'normal',
        IsDeleted INTEGER NOT NULL DEFAULT 0,
        LastScanTime TEXT NOT NULL DEFAULT (datetime('now','localtime'))
      );
      CREATE TABLE IF NOT EXISTS File_Category (
        Id TEXT PRIMARY KEY NOT NULL,
        Name TEXT NOT NULL,
        Icon TEXT NOT NULL DEFAULT 'el-icon-collection-tag',
        Description TEXT NOT NULL DEFAULT '',
        Color TEXT NOT NULL DEFAULT '',
        SortOrder INTEGER NOT NULL DEFAULT 0,
        MoveFiles INTEGER NOT NULL DEFAULT 0,
        TargetPath TEXT,
        CreatedAt TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
      CREATE TABLE IF NOT EXISTS File_Category_Relation (
        FileId INTEGER NOT NULL,
        CategoryId TEXT NOT NULL,
        CreatedAt TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        PRIMARY KEY(FileId, CategoryId),
        FOREIGN KEY(FileId) REFERENCES File_Index(Id),
        FOREIGN KEY(CategoryId) REFERENCES File_Category(Id)
      );
      CREATE TABLE IF NOT EXISTS Scan_Task (
        Id TEXT PRIMARY KEY NOT NULL,
        RootPath TEXT NOT NULL,
        Status TEXT NOT NULL,
        Processed INTEGER NOT NULL DEFAULT 0,
        Folders INTEGER NOT NULL DEFAULT 0,
        Written INTEGER NOT NULL DEFAULT 0,
        Errors INTEGER NOT NULL DEFAULT 0,
        Message TEXT,
        StartedAt TEXT,
        FinishedAt TEXT
      );
      CREATE TABLE IF NOT EXISTS File_Type (
        Code TEXT PRIMARY KEY NOT NULL,
        Name TEXT NOT NULL,
        Extensions TEXT NOT NULL DEFAULT '',
        Icon TEXT NOT NULL DEFAULT 'file',
        Preview INTEGER NOT NULL DEFAULT 0,
        SortOrder INTEGER NOT NULL DEFAULT 0
      );
      CREATE TABLE IF NOT EXISTS Software_Source (
        Code TEXT PRIMARY KEY NOT NULL,
        Name TEXT NOT NULL,
        Icon TEXT NOT NULL DEFAULT ''
      );
      CREATE TABLE IF NOT EXISTS Software_Rule (
        Code TEXT PRIMARY KEY NOT NULL,
        Name TEXT NOT NULL,
        Icon TEXT NOT NULL DEFAULT '',
        Paths TEXT NOT NULL DEFAULT '',
        Keywords TEXT NOT NULL DEFAULT '',
        Priority INTEGER NOT NULL DEFAULT 0,
        Enabled INTEGER NOT NULL DEFAULT 1
      );
      CREATE TABLE IF NOT EXISTS File_Source_Override (
        FullPath TEXT PRIMARY KEY NOT NULL,
        SourceId TEXT NOT NULL,
        SourceType TEXT NOT NULL DEFAULT 'manual',
        UpdatedAt TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
      CREATE TABLE IF NOT EXISTS System_Config (
        Key TEXT PRIMARY KEY NOT NULL,
        Value TEXT NOT NULL DEFAULT '',
        UpdatedAt TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
    "#,
    )
    .map_err(|e| e.to_string())?;

    // 老版本工程留下的表结构升级
    add_column(&conn, "File_Index", "AccessTime", "TEXT");
    add_column(&conn, "File_Index", "IsDirectory", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "File_Index", "ParentPath", "TEXT");
    add_column(&conn, "File_Index", "ParentId", "INTEGER");
    add_column(&conn, "File_Index", "Drive", "TEXT");
    add_column(&conn, "File_Index", "FileIdentity", "TEXT");
    add_column(&conn, "File_Index", "Status", "TEXT NOT NULL DEFAULT 'normal'");
    // 设计文档 6.10：QuickHash 为“大小 + 前 64KB”的快速指纹，Hash 为全文 MD5
    add_column(&conn, "File_Index", "QuickHash", "TEXT");
    add_column(&conn, "File_Index", "Hash", "TEXT");
    add_column(&conn, "File_Index", "HashTime", "TEXT");
    add_column(&conn, "Scan_Root", "LastScanTime", "TEXT");
    // Origin: manual = 用户自己选的目录，auto = 软件来源/常用目录等自动挂的，
    // 「指定目录」页只展示 manual 的那些
    add_column(&conn, "Scan_Root", "Origin", "TEXT NOT NULL DEFAULT 'manual'");
    // 老库里没有 Origin，凡是与软件来源 DataPath 重合的范围都补成 auto
    // （已被用户移除的来源不算：Dismissed=1 的行不再占用扫描范围）
    let _ = conn.execute(
        "UPDATE Scan_Root SET Origin='auto' WHERE Path IN (SELECT DataPath FROM Software_Source WHERE TRIM(DataPath)<>'' AND COALESCE(Dismissed,0)=0)",
        [],
    );
    add_column(&conn, "Scan_Task", "Folders", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "Scan_Task", "Written", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "Scan_Task", "Message", "TEXT");
    add_column(&conn, "File_Category", "Icon", "TEXT NOT NULL DEFAULT 'el-icon-collection-tag'");
    add_column(&conn, "File_Category", "Description", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "File_Category", "Color", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "File_Category", "SortOrder", "INTEGER NOT NULL DEFAULT 0");
    // 设计文档 10.8 / 9.7：分类与软件来源支持访问密码，只存加盐哈希
    add_column(&conn, "File_Category", "PasswordHash", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "Software_Source", "PasswordHash", "TEXT NOT NULL DEFAULT ''");
    // 设计文档 9.6：软件来源需要保存安装状态、安装路径、文件存储路径与字段来源
    add_column(&conn, "Software_Source", "Installed", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "Software_Source", "InstallPath", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "Software_Source", "DataPath", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "Software_Source", "Manual", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "Software_Source", "Detected", "INTEGER NOT NULL DEFAULT 0");
    add_column(&conn, "Software_Source", "Note", "TEXT NOT NULL DEFAULT ''");
    add_column(&conn, "Software_Source", "UpdatedAt", "TEXT NOT NULL DEFAULT ''");
    // 设计文档 9.6：用户移除过的来源留一条 Dismissed=1 的记录，自动探测不再把它写回来
    add_column(&conn, "Software_Source", "Dismissed", "INTEGER NOT NULL DEFAULT 0");

    conn.execute_batch(
        r#"
      CREATE INDEX IF NOT EXISTS IX_File_UpdateTime ON File_Index(UpdateTime);
      CREATE INDEX IF NOT EXISTS IX_File_CreateTime ON File_Index(CreateTime);
      CREATE INDEX IF NOT EXISTS IX_File_Extension ON File_Index(Extension);
      CREATE INDEX IF NOT EXISTS IX_File_Source ON File_Index(SourceId);
      CREATE INDEX IF NOT EXISTS IX_File_OriginalPath ON File_Index(OriginalPath);
      CREATE INDEX IF NOT EXISTS IX_File_Parent ON File_Index(ParentPath);
      CREATE INDEX IF NOT EXISTS IX_File_Dir ON File_Index(IsDirectory);
      CREATE INDEX IF NOT EXISTS IX_File_Type ON File_Index(FileType);
      CREATE INDEX IF NOT EXISTS IX_File_Drive ON File_Index(Drive);
      CREATE INDEX IF NOT EXISTS IX_File_Type_Update ON File_Index(FileType, UpdateTime);
      CREATE INDEX IF NOT EXISTS IX_File_Status ON File_Index(Status);
      CREATE INDEX IF NOT EXISTS IX_Rel_Category ON File_Category_Relation(CategoryId);
      CREATE INDEX IF NOT EXISTS IX_File_QuickHash ON File_Index(QuickHash);
      CREATE INDEX IF NOT EXISTS IX_File_Hash ON File_Index(Hash);
    "#,
    )
    .map_err(|e| e.to_string())?;

    // 设计文档 6.6：历史类型编码迁移。旧索引写的是 spreadsheet / presentation，
    // 以及大量扩展名没被识别时留下的 other，会让瀑布流里所有卡片长一个样。
    migrate_file_types(&conn)?;
    init_fulltext(&conn)?;
    Ok(())
}

// ---------------- 全文检索（设计文档 6.12） ----------------

/// FTS5 虚表 + 抽取状态表。状态表记“处理过”（含成功与跳过），避免同一文件被反复重试。
fn init_fulltext(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
      CREATE VIRTUAL TABLE IF NOT EXISTS FT_Text USING fts5(
        Content,
        FileId UNINDEXED,
        tokenize = 'trigram'
      );
      CREATE TABLE IF NOT EXISTS File_Text_State (
        FileId INTEGER PRIMARY KEY NOT NULL,
        Chars INTEGER NOT NULL DEFAULT 0,
        IndexedAt TEXT NOT NULL DEFAULT (datetime('now','localtime'))
      );
    "#,
    )
    .map_err(|e| format!("全文索引表创建失败：{}", e))?;
    // 设计文档 6.12.2：记住抽取时的修改时间与大小，文件被改写后要重抽，否则搜到的是旧正文
    add_column(conn, "File_Text_State", "UpdateTime", "TEXT");
    add_column(conn, "File_Text_State", "FileSize", "INTEGER NOT NULL DEFAULT -1");
    // 4.0.5：抽取规则升级（按段落落库，供"命中上下文"使用）。旧记录 TextVersion=0，
    // 会排进重抽队列，只重抽正文、不动索引本身。
    add_column(conn, "File_Text_State", "TextVersion", "INTEGER NOT NULL DEFAULT 0");
    // 老版本写的记录没有时间戳（FileSize 恒为 -1）。回填成当前索引里的值，
    // 免得升级后把几百个没改动过的文件全部重抽一遍。
    conn.execute(
        "UPDATE File_Text_State SET
           UpdateTime = COALESCE((SELECT COALESCE(UpdateTime, '') FROM File_Index WHERE Id = FileId), ''),
           FileSize = COALESCE((SELECT FileSize FROM File_Index WHERE Id = FileId), -1)
         WHERE FileSize < 0",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 把历史文件类型编码对齐到设计文档 6.2 的类型：excel / powerpoint / word / pdf 等。
/// 每一步都只处理还没正确的行，可重复执行。
fn migrate_file_types(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
      UPDATE File_Index SET FileType='excel' WHERE FileType='spreadsheet';
      UPDATE File_Index SET FileType='powerpoint' WHERE FileType='presentation';
      UPDATE File_Index SET FileType='folder' WHERE IsDirectory=1 AND FileType<>'folder';
      -- 旧索引把 doc/docx/pdf/txt 一律记成 document，这里按扩展名拆开
      UPDATE File_Index SET FileType='word' WHERE FileType='document' AND lower(Extension) IN ('doc','docx','docm','dotx','wps','rtf');
      UPDATE File_Index SET FileType='excel' WHERE FileType='document' AND lower(Extension) IN ('xls','xlsx','xlsm','csv','et');
      UPDATE File_Index SET FileType='powerpoint' WHERE FileType='document' AND lower(Extension) IN ('ppt','pptx','pptm','dps');
      UPDATE File_Index SET FileType='pdf' WHERE FileType='document' AND lower(Extension)='pdf';
      UPDATE File_Index SET FileType='word' WHERE FileType='other' AND lower(Extension) IN ('doc','docx','docm','dotx','wps','rtf');
      UPDATE File_Index SET FileType='excel' WHERE FileType='other' AND lower(Extension) IN ('xls','xlsx','xlsm','csv','et');
      UPDATE File_Index SET FileType='powerpoint' WHERE FileType='other' AND lower(Extension) IN ('ppt','pptx','pptm','dps');
      UPDATE File_Index SET FileType='pdf' WHERE FileType='other' AND lower(Extension)='pdf';
      UPDATE File_Index SET FileType='image' WHERE FileType='other' AND lower(Extension) IN ('jpg','jpeg','png','gif','bmp','webp','ico','tif','tiff','svg');
      UPDATE File_Index SET FileType='video' WHERE FileType='other' AND lower(Extension) IN ('mp4','m4v','avi','mkv','mov','wmv','flv','rmvb','rm','mts','m2ts','webm','mpg','mpeg','3gp','vob','asf','f4v','ogv');
      UPDATE File_Index SET FileType='audio' WHERE FileType='other' AND lower(Extension) IN ('mp3','wav','flac','aac','m4a','ogg','wma','opus','amr');
      UPDATE File_Index SET FileType='archive' WHERE FileType='other' AND lower(Extension) IN ('zip','rar','7z','gz','tar','bz2','xz');
      UPDATE File_Index SET FileType='program' WHERE FileType='other' AND lower(Extension) IN ('msi','msix','appx');
      UPDATE File_Index SET FileType='program' WHERE FileType='other' AND lower(Extension) IN ('exe','dll','com','bat','cmd','sh');
      UPDATE File_Index SET FileType='code' WHERE FileType='other' AND lower(Extension) IN ('cs','js','ts','vue','html','htm','css','py','rs','java','c','cpp','h','go','php');
      UPDATE File_Index SET FileType='data' WHERE FileType='other' AND lower(Extension) IN ('db','sqlite','json','xml','sql','yml','yaml','dat');
      UPDATE File_Index SET FileType='document' WHERE FileType='other' AND lower(Extension) IN ('txt','md','log','ini','cfg','properties');
      UPDATE File_Index SET FileType='shortcut' WHERE FileType='other' AND lower(Extension) IN ('lnk','url');
    "#,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------- 扫描范围

pub fn get_roots(path: &str) -> Result<Vec<ScanRoot>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare("SELECT Path, Enabled, LastScanTime, Origin FROM Scan_Root ORDER BY Path")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ScanRoot {
                path: r.get(0)?,
                enabled: r.get::<_, i64>(1)? != 0,
                last_scan_time: r.get(2)?,
                origin: r.get(3).unwrap_or_else(|_| "manual".to_string()),
            })
        })
        .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| e.to_string())?);
    }
    Ok(result)
}

pub fn active_roots(path: &str) -> Result<Vec<String>, String> {
    Ok(get_roots(path)?
        .into_iter()
        .filter(|r| r.enabled)
        .map(|r| r.path)
        .collect())
}

/// 手动添加扫描范围（用户自己选的目录，计入「指定目录」列表）
pub fn add_root(path: &str, root: &str) -> Result<(), String> {
    add_root_with_origin(path, root, "manual")
}

/// 带来源地添加扫描范围：auto 用于软件来源等系统自动挂载的目录，
/// 这类范围照样参与扫描与索引，但不出现在「指定目录」列表里。
pub fn add_root_with_origin(path: &str, root: &str, origin: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "INSERT INTO Scan_Root(Path, Enabled, Origin) VALUES(?1,1,?2)
         ON CONFLICT(Path) DO UPDATE SET Enabled=1,
           Origin=CASE WHEN excluded.Origin='manual' THEN 'manual' ELSE Scan_Root.Origin END",
        params![root, origin],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 移除扫描范围：只停用并清理该范围内的索引，不删除用户的物理文件。
pub fn remove_root(path: &str, root: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute("UPDATE Scan_Root SET Enabled=0 WHERE Path=?1", [root])
        .map_err(|e| e.to_string())?;
    let like = like_prefix(root);
    // 先按该范围的索引行清掉挂在 FileId 上的附属数据（预热状态、全文索引、分类关系），
    // 否则 File_Index 删掉后这些行成了孤儿，预热百分比和全文搜索还会命中已移除目录
    let scope = "SELECT Id FROM File_Index WHERE CurrentPath LIKE ?1 ESCAPE '\\' OR CurrentPath = ?2";
    conn.execute(
        &format!("DELETE FROM FT_Text WHERE FileId IN ({scope})"),
        params![like, root],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        &format!("DELETE FROM File_Text_State WHERE FileId IN ({scope})"),
        params![like, root],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        &format!("DELETE FROM File_Category_Relation WHERE FileId IN ({scope})"),
        params![like, root],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM File_Index WHERE CurrentPath LIKE ?1 ESCAPE '\\' OR CurrentPath = ?2",
        params![like, root],
    )
    .map_err(|e| e.to_string())?;
    // 该范围的扫描任务记录一并清掉，重新添加时状态从 0 重新开始
    conn.execute("DELETE FROM Scan_Task WHERE RootPath=?1", [root])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn set_root_enabled(path: &str, root: &str, enabled: bool) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE Scan_Root SET Enabled=?2 WHERE Path=?1",
        params![root, enabled as i32],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn touch_root(path: &str, root: &str, at: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute("UPDATE Scan_Root SET LastScanTime=?2 WHERE Path=?1", params![root, at])
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------- 文件索引写入

/// 一条待写入的文件或文件夹记录。
pub struct FileRow {
    pub name: String,
    pub ext: String,
    pub full: String,
    pub parent: String,
    pub drive: String,
    pub size: i64,
    pub created: Option<String>,
    pub updated: Option<String>,
    pub accessed: Option<String>,
    pub kind: String,
    pub is_dir: bool,
}

/// 批量写入。同一路径以覆盖方式更新，OriginalPath 保留首次入库时的位置。
pub fn upsert_files(path: &str, batch: &[FileRow]) -> Result<usize, String> {
    if batch.is_empty() {
        return Ok(0);
    }
    let mut conn = connect(path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                r#"
          INSERT INTO File_Index(FileName, Extension, OriginalPath, CurrentPath, ParentPath, Drive,
                                 FileSize, CreateTime, UpdateTime, AccessTime, FileType, IsDirectory,
                                 Status, IsDeleted, LastScanTime)
          VALUES(?1,?2,?3,?3,?4,?5,?6,?7,?8,?9,?10,?11,'normal',0,datetime('now','localtime'))
          ON CONFLICT(CurrentPath) DO UPDATE SET
            FileName=excluded.FileName,
            Extension=excluded.Extension,
            ParentPath=excluded.ParentPath,
            Drive=excluded.Drive,
            FileSize=excluded.FileSize,
            CreateTime=COALESCE(excluded.CreateTime, File_Index.CreateTime),
            UpdateTime=excluded.UpdateTime,
            AccessTime=excluded.AccessTime,
            FileType=excluded.FileType,
            IsDirectory=excluded.IsDirectory,
            Status='normal',
            IsDeleted=0,
            LastScanTime=datetime('now','localtime')
        "#,
            )
            .map_err(|e| e.to_string())?;
        for row in batch {
            stmt.execute(params![
                row.name,
                row.ext,
                row.full,
                row.parent,
                row.drive,
                row.size,
                row.created,
                row.updated,
                row.accessed,
                row.kind,
                row.is_dir as i32
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(batch.len())
}

/// 把某个路径（含其子项）标记为失效，用于删除和移动事件。
pub fn mark_deleted(path: &str, target: &str) -> Result<usize, String> {
    let conn = connect(path)?;
    let trimmed = target.trim_end_matches('\\');
    let like = like_prefix(trimmed);
    let changed = conn
        .execute(
            "UPDATE File_Index SET Status='deleted', IsDeleted=1
             WHERE CurrentPath = ?2 OR CurrentPath LIKE ?1 ESCAPE '\\'",
            params![like, target],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed)
}

/// 清理隐藏条目时用的路径清单：只取当前有效记录，避免对已删除条目做无用的磁盘探测。
pub fn valid_paths(path: &str) -> Result<Vec<(String, bool)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare("SELECT CurrentPath, COALESCE(IsDirectory,0) FROM File_Index WHERE IsDeleted = 0")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let p: String = r.get(0)?;
            let d: i64 = r.get(1)?;
            Ok((p, d != 0))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in rows.flatten() {
        out.push(item);
    }
    Ok(out)
}

/// 逐条标记删除（不连带子路径），用于清理隐藏文件。
pub fn mark_deleted_files(path: &str, targets: &[String]) -> Result<usize, String> {
    if targets.is_empty() {
        return Ok(0);
    }
    let mut conn = connect(path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut changed = 0usize;
    {
        let mut stmt = tx
            .prepare("UPDATE File_Index SET Status='deleted', IsDeleted=1 WHERE CurrentPath = ?1 AND IsDeleted = 0")
            .map_err(|e| e.to_string())?;
        for target in targets {
            changed += stmt.execute(params![target]).unwrap_or(0);
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(changed)
}

/// 扫描结束后，把本次没有被扫到的记录标记失效，避免删除的文件一直占着索引。
pub fn prune_missing(db_path: &str, scan_root: &str, cutoff: &str) -> Result<usize, String> {
    let conn = connect(db_path)?;
    let trimmed = scan_root.trim_end_matches('\\');
    let like = like_prefix(trimmed);
    let changed = conn
        .execute(
            "UPDATE File_Index SET Status='deleted', IsDeleted=1
             WHERE IsDeleted=0 AND LastScanTime < ?2
               AND (CurrentPath = ?3 OR CurrentPath LIKE ?1 ESCAPE '\\')",
            params![like, cutoff, scan_root],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed)
}

// ---------------------------------------------------------------- 查询

fn order_clause(view: &str) -> &'static str {
    match view {
        "created" => "IsDirectory DESC, COALESCE(CreateTime,'') DESC, Id DESC",
        "updated" | "recent" => "IsDirectory DESC, COALESCE(UpdateTime,'') DESC, Id DESC",
        "type" => "IsDirectory DESC, FileType COLLATE NOCASE, FileName COLLATE NOCASE",
        "source" => "IsDirectory DESC, COALESCE(SourceId,''), FileName COLLATE NOCASE",
        "name" => "IsDirectory DESC, FileName COLLATE NOCASE",
        _ => "IsDirectory DESC, COALESCE(UpdateTime,'') DESC, Id DESC",
    }
}

/// 用户选择的排序（设计文档 3.6.1）：sort = name / size / time，order = asc / desc。
/// 文件夹始终排在文件之前，不参与大小排序；sort 为空时退回视图默认排序。
fn sort_clause(sort: Option<&str>, order: Option<&str>) -> Option<&'static str> {
    let sort = sort.map(|v| v.trim()).filter(|v| !v.is_empty())?;
    let asc = matches!(order.map(|v| v.trim()), Some("asc"));
    Some(match (sort, asc) {
        ("name", true) => "IsDirectory DESC, FileName COLLATE NOCASE ASC",
        ("name", false) => "IsDirectory DESC, FileName COLLATE NOCASE DESC",
        ("size", true) => "IsDirectory DESC, FileSize ASC, FileName COLLATE NOCASE",
        ("size", false) => "IsDirectory DESC, FileSize DESC, FileName COLLATE NOCASE",
        ("time", true) => "IsDirectory DESC, COALESCE(UpdateTime,'') ASC, Id ASC",
        ("time", false) => "IsDirectory DESC, COALESCE(UpdateTime,'') DESC, Id DESC",
        _ => "IsDirectory DESC, COALESCE(UpdateTime,'') DESC, Id DESC",
    })
}

/// 统一列表查询：关键字 + 视图排序 + 类型过滤 + 目录过滤 + 分页。
/// 日期区间条件（含端点，设计文档 4.7）：
/// 起始日从当天 00:00:00 起算，结束日算到当天 23:59:59；只给一端时按单边区间处理。
/// UpdateTime 存的是 "yyyy-MM-dd HH:mm:ss"，字符串比较等价于时间比较，可以直接走索引。
fn date_where(
    where_sql: &mut String,
    args: &mut Vec<Value>,
    date_from: Option<&str>,
    date_to: Option<&str>,
    column: &str,
) {
    if let Some(from) = date_from.map(|v| v.trim()).filter(|v| !v.is_empty()) {
        where_sql.push_str(&format!(" AND {} >= ?", column));
        args.push(Value::Text(format!("{} 00:00:00", from)));
    }
    if let Some(to) = date_to.map(|v| v.trim()).filter(|v| !v.is_empty()) {
        where_sql.push_str(&format!(" AND {} <= ?", column));
        args.push(Value::Text(format!("{} 23:59:59", to)));
    }
}

pub fn list_files(
    path: &str,
    keyword: &str,
    view: &str,
    kind: &str,
    parent: Option<&str>,
    page: i64,
    size: i64,
    date_from: Option<&str>,
    date_to: Option<&str>,
    sort: Option<&str>,
    order: Option<&str>,
    include_dirs: Option<bool>,
) -> Result<Page<FileItem>, String> {
    // 列表是最热的读路径：复用本线程连接，不每次 open SQLite
    with_conn(path, |conn| {
    let mut where_sql = String::from(" WHERE IsDeleted=0");
    // Some(false)：首页这类入口只要文件；None 与 Some(true) 保持原样（设计文档 4.1 / 4.3.1）
    if include_dirs == Some(false) {
        where_sql.push_str(" AND IsDirectory=0");
    }
    let mut args: Vec<Value> = Vec::new();

    let kw = keyword.trim();
    if !kw.is_empty() {
        where_sql.push_str(" AND (FileName LIKE ? ESCAPE '\\' OR CurrentPath LIKE ? ESCAPE '\\')");
        let like = format!("%{}%", esc_like(kw));
        args.push(Value::Text(like.clone()));
        args.push(Value::Text(like));
    }

    if !kind.is_empty() {
        let types = kind_types(kind);
        if !types.is_empty() {
            let marks = vec!["?"; types.len()].join(",");
            where_sql.push_str(&format!(" AND FileType IN ({})", marks));
            for t in types {
                args.push(Value::Text(t.to_string()));
            }
        } else {
            // 认不出来的类型编码一律查空：宁可空列表，也不能默默返回全部文件
            where_sql.push_str(" AND 1=0");
        }
    }

    if let Some(parent_path) = parent {
        if !parent_path.is_empty() {
            where_sql.push_str(" AND ParentPath = ?");
            args.push(Value::Text(parent_path.to_string()));
        }
    }

    date_where(&mut where_sql, &mut args, date_from, date_to, "UpdateTime");
    excluded_where(&mut where_sql, &mut args, "");

    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM File_Index{}", where_sql),
            params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .unwrap_or(0);

    let page = page.max(1);
    let size = size.clamp(1, 1000);
    let offset = (page - 1) * size;
    let order_sql = sort_clause(sort, order).unwrap_or_else(|| order_clause(view));
    let sql = format!(
        "SELECT {} FROM File_Index{} ORDER BY {} LIMIT ? OFFSET ?",
        FILE_COLUMNS, where_sql, order_sql
    );
    let mut query_args = args.clone();
    query_args.push(Value::Integer(size));
    query_args.push(Value::Integer(offset));

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params_from_iter(query_args.iter()), row_to_item).map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(Page { items, total, page, size })
    })
}

/// 按路径批量取条目（最近访问用）：只返回仍存在、未被删除的记录。
/// 访问记录只存本地路径，是否还能展示由索引说了算，失效路径直接不返回。
pub fn files_by_paths(path: &str, paths: &[String]) -> Result<Vec<FileItem>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let conn = connect(path)?;
    let mut items = Vec::new();
    // 分批拼 IN 条件，避免一条 SQL 超过 SQLite 的参数上限
    for chunk in paths.chunks(200) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut where_sql = format!(" WHERE IsDeleted=0 AND CurrentPath IN ({})", marks);
        let mut args: Vec<Value> = chunk.iter().map(|p| Value::Text(p.clone())).collect();
        excluded_where(&mut where_sql, &mut args, "");
        let sql = format!("SELECT {} FROM File_Index{}", FILE_COLUMNS, where_sql);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), row_to_item)
            .map_err(|e| e.to_string())?;
        for row in rows {
            items.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(items)
}

/// 软件来源记录：自动探测与手动配置共用一行，Manual=1 表示用户改过，探测不覆盖。
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct SoftwareSourceRow {
    pub code: String,
    pub name: String,
    pub icon: String,
    pub installed: bool,
    pub install_path: String,
    pub data_path: String,
    pub manual: bool,
    pub detected: bool,
    pub note: String,
    pub file_count: i64,
    /// 是否设了访问密码（只暴露有没有，不传哈希）
    #[serde(default)]
    pub has_password: bool,
}

/// 目录前缀计数：统计某个软件文件传输目录下已建立索引的文件。
/// 不用 LIKE：路径里的 '_' 在 LIKE 里是通配符，`D:\ZD_CustomerInformation` 这种目录会把
/// 相邻目录的文件一起算进来，数量就虚高；这里改成按前缀长度精确比较。
pub fn count_under(path: &str, prefix: &str) -> Result<i64, String> {
    let base = prefix.trim_end_matches('\\');
    if base.trim().is_empty() {
        return Ok(0);
    }
    let conn = connect(path)?;
    let deeper = format!("{}\\", base);
    let count = conn
        .query_row(
            "SELECT COUNT(*) FROM File_Index
             WHERE IsDeleted = 0 AND IsDirectory = 0
               AND (CurrentPath = ?1 OR substr(CurrentPath, 1, length(?2)) = ?2)",
            params![base, deeper],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(count)
}

pub fn get_software_sources(path: &str) -> Result<Vec<SoftwareSourceRow>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT Code, Name, COALESCE(Icon,''), COALESCE(Installed,0), COALESCE(InstallPath,''),
                    COALESCE(DataPath,''), COALESCE(Manual,0), COALESCE(Detected,0), COALESCE(Note,''),
                    CASE WHEN COALESCE(PasswordHash,'') = '' THEN 0 ELSE 1 END
             FROM Software_Source WHERE COALESCE(Dismissed,0) = 0
             ORDER BY COALESCE(Installed,0) DESC, Name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SoftwareSourceRow {
                code: r.get(0)?,
                name: r.get(1)?,
                icon: r.get(2)?,
                installed: r.get::<_, i64>(3)? != 0,
                install_path: r.get(4)?,
                data_path: r.get(5)?,
                manual: r.get::<_, i64>(6)? != 0,
                detected: r.get::<_, i64>(7)? != 0,
                note: r.get(8)?,
                file_count: 0,
                has_password: r.get::<_, i64>(9)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let mut item = row.map_err(|e| e.to_string())?;
        item.file_count = count_under(path, &item.data_path).unwrap_or(0);
        out.push(item);
    }
    Ok(out)
}

/// 保存一行软件来源；manual=true 表示这是用户手动设定，后续探测不再覆盖。
pub fn save_software_source(path: &str, row: &SoftwareSourceRow, manual: bool) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "INSERT INTO Software_Source(Code, Name, Icon, Installed, InstallPath, DataPath, Manual, Detected, Note, UpdatedAt)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(Code) DO UPDATE SET
            Name=excluded.Name,
            Icon=excluded.Icon,
            Installed=excluded.Installed,
            InstallPath=excluded.InstallPath,
            DataPath=excluded.DataPath,
            Manual=excluded.Manual,
            Detected=excluded.Detected,
            Note=excluded.Note,
            UpdatedAt=excluded.UpdatedAt",
        params![
            row.code,
            row.name,
            row.icon,
            if row.installed { 1 } else { 0 },
            row.install_path,
            row.data_path,
            if manual { 1 } else { 0 },
            if row.detected { 1 } else { 0 },
            row.note,
            now_string()
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 移除一条软件来源：只删这条配置，索引记录与磁盘文件都不动（设计文档 9.6）。
/// 实现上是把行标成 Dismissed=1 而不是物理删除——否则下一次自动探测会把它原样写回来，
/// 表现就是"微信、QQ 怎么都移除不掉"。
pub fn delete_software_source(path: &str, code: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE Software_Source SET Dismissed = 1, UpdatedAt = ?2 WHERE Code = ?1",
        params![code, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 把被移除过的来源重新放出来（用户在设置里重新登记同一个内置软件时用）。
pub fn restore_software_source(path: &str, code: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE Software_Source SET Dismissed = 0, UpdatedAt = ?2 WHERE Code = ?1",
        params![code, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 自动探测只覆盖手动标记为 0 的字段，避免把用户设置冲掉；
/// 用户移除过（Dismissed=1）的来源直接跳过，不再复活。
pub fn apply_detection(path: &str, row: &SoftwareSourceRow) -> Result<(), String> {
    let conn = connect(path)?;
    let existing: Option<(i64, i64, i64)> = conn
        .query_row(
            "SELECT COALESCE(Manual,0), COALESCE(Installed,0), COALESCE(Dismissed,0) FROM Software_Source WHERE Code = ?1",
            params![row.code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    if let Some((manual, _, dismissed)) = existing {
        if dismissed != 0 {
            // 用户已经明确移除过这份来源：探测结果不入库、不复活
            return Ok(());
        }
        if manual != 0 {
            // 手动配置优先：只更新探测标记与说明，不动状态和路径
            conn.execute(
                "UPDATE Software_Source SET Detected=?2, Note=?3, UpdatedAt=?4 WHERE Code=?1",
                params![row.code, if row.detected { 1 } else { 0 }, row.note, now_string()],
            )
            .map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    save_software_source(path, row, false)
}

/// 清除手动标记：等价于"恢复自动探测"，下一次探测会重新覆盖状态与路径。
pub fn clear_manual(path: &str, code: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE Software_Source SET Manual = 0, UpdatedAt = ?2 WHERE Code = ?1",
        params![code, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 某个软件来源下的文件：按文件存储路径前缀过滤，不改变物理目录关系。
/// `keyword` 非空时再按文件名包含过滤（顶部搜索框在该来源里同样生效）。
pub fn source_files(
    path: &str,
    code: &str,
    page: i64,
    size: i64,
    date_from: Option<&str>,
    date_to: Option<&str>,
    sort: Option<&str>,
    order: Option<&str>,
    keyword: &str,
) -> Result<Page<FileItem>, String> {
    let conn = connect(path)?;
    let prefix: String = conn
        .query_row(
            "SELECT COALESCE(DataPath,'') FROM Software_Source WHERE Code = ?1",
            params![code],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if prefix.trim().is_empty() {
        return Ok(Page { items: Vec::new(), total: 0, page: page.max(1), size: size.clamp(1, 1000) });
    }
    let pattern = format!("{}{}%", prefix.trim_end_matches('\\'), "\\");
    let mut where_sql =
        String::from(" WHERE IsDeleted = 0 AND IsDirectory = 0 AND (CurrentPath = ? OR CurrentPath LIKE ?)");
    let mut args: Vec<Value> = vec![Value::Text(prefix.clone()), Value::Text(pattern)];
    date_where(&mut where_sql, &mut args, date_from, date_to, "UpdateTime");
    let kw = keyword.trim();
    if !kw.is_empty() {
        where_sql.push_str(" AND FileName LIKE ?");
        args.push(Value::Text(format!("%{}%", kw)));
    }
    excluded_where(&mut where_sql, &mut args, "");

    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM File_Index{}", where_sql),
            params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;

    let page = page.max(1);
    let size = size.clamp(1, 1000);
    let offset = (page - 1) * size;
    let order_sql = sort_clause(sort, order).unwrap_or("IsDirectory DESC, COALESCE(UpdateTime,'') DESC, Id DESC");
    let sql = format!(
        "SELECT {} FROM File_Index{} ORDER BY {} LIMIT ? OFFSET ?",
        FILE_COLUMNS, where_sql, order_sql
    );
    let mut query_args = args.clone();
    query_args.push(Value::Integer(size));
    query_args.push(Value::Integer(offset));
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params_from_iter(query_args.iter()), row_to_item)
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(Page { items, total, page, size })
}
pub fn get_file_detail(path: &str, id: i64) -> Result<Option<FileDetail>, String> {
    let conn = connect(path)?;
    let detail = conn
        .query_row(
            "SELECT Id, FileName, Extension, CurrentPath, OriginalPath, COALESCE(ParentPath,''),
                    COALESCE(Drive,''), FileSize, CreateTime, UpdateTime, AccessTime, FileType,
                    IsDirectory, SourceType, SourceId, Status, LastScanTime
             FROM File_Index WHERE Id = ?1",
            params![id],
            |r| {
                Ok(FileDetail {
                    id: r.get(0)?,
                    file_name: r.get(1)?,
                    extension: r.get(2)?,
                    current_path: r.get(3)?,
                    original_path: r.get(4)?,
                    parent_path: r.get(5)?,
                    drive: r.get(6)?,
                    file_size: r.get(7)?,
                    create_time: r.get(8)?,
                    update_time: r.get(9)?,
                    access_time: r.get(10)?,
                    file_type: r.get(11)?,
                    is_directory: r.get::<_, i64>(12)? != 0,
                    source_type: r.get(13)?,
                    source_id: r.get(14)?,
                    status: r.get(15)?,
                    scan_time: r.get(16)?,
                    categories: Vec::new(),
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let mut detail = match detail {
        Some(d) => d,
        None => return Ok(None),
    };
    let mut stmt = conn
        .prepare(
            "SELECT c.Id, c.Name FROM File_Category c
             JOIN File_Category_Relation r ON r.CategoryId = c.Id
             WHERE r.FileId = ?1 ORDER BY c.SortOrder, c.Name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![id], |r| {
            Ok(CategoryRef { id: r.get(0)?, name: r.get(1)? })
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        detail.categories.push(row.map_err(|e| e.to_string())?);
    }
    Ok(Some(detail))
}

/// 左侧目录树：按需加载下一层目录。
pub fn folder_children_dirs(path: &str, parent: &str) -> Result<Vec<TreeNode>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT f.CurrentPath, f.FileName,
                    EXISTS(SELECT 1 FROM File_Index c
                           WHERE c.ParentPath = f.CurrentPath AND c.IsDirectory = 1 AND c.IsDeleted = 0)
             FROM File_Index f
             WHERE f.ParentPath = ?1 AND f.IsDirectory = 1 AND f.IsDeleted = 0
             ORDER BY f.FileName COLLATE NOCASE",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![parent], |r| {
            Ok(TreeNode {
                path: r.get(0)?,
                name: r.get(1)?,
                has_children: r.get::<_, i64>(2)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(items)
}

pub fn counts(path: &str) -> Result<IndexCounts, String> {
    let conn = connect(path)?;
    let files: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM File_Index WHERE IsDeleted=0 AND IsDirectory=0",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let folders: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM File_Index WHERE IsDeleted=0 AND IsDirectory=1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let size: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(FileSize),0) FROM File_Index WHERE IsDeleted=0 AND IsDirectory=0",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(IndexCounts { files, folders, size })
}


// ---------------------------------------------------------------- 自定义分类

pub fn create_category(path: &str, category: &Category) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "INSERT INTO File_Category(Id,Name,Icon,Description,Color,SortOrder,MoveFiles,TargetPath)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            category.id,
            category.name,
            category.icon,
            category.description,
            category.color,
            category.sort_order,
            category.move_files as i32,
            category.target_path
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn update_category(path: &str, category: &Category) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE File_Category
         SET Name=?2, Icon=?3, Description=?4, Color=?5, SortOrder=?6, MoveFiles=?7, TargetPath=?8
         WHERE Id=?1",
        params![
            category.id,
            category.name,
            category.icon,
            category.description,
            category.color,
            category.sort_order,
            category.move_files as i32,
            category.target_path
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 删除分类只删分类和关联关系，绝不删除物理文件。
pub fn delete_category(path: &str, id: &str) -> Result<(), String> {
    let mut conn = connect(path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM File_Category_Relation WHERE CategoryId=?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM File_Category WHERE Id=?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn get_categories(path: &str) -> Result<Vec<Category>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT c.Id, c.Name, COALESCE(c.Icon,''), COALESCE(c.Description,''), COALESCE(c.Color,''),
                    c.SortOrder, c.MoveFiles, c.TargetPath,
                    (SELECT COUNT(*) FROM File_Category_Relation r
                       JOIN File_Index f ON f.Id = r.FileId
                      WHERE r.CategoryId = c.Id AND f.IsDeleted = 0),
                    CASE WHEN COALESCE(c.PasswordHash,'') = '' THEN 0 ELSE 1 END
             FROM File_Category c ORDER BY c.SortOrder, c.Name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Category {
                id: r.get(0)?,
                name: r.get(1)?,
                icon: r.get(2)?,
                description: r.get(3)?,
                color: r.get(4)?,
                sort_order: r.get(5)?,
                move_files: r.get::<_, i64>(6)? != 0,
                target_path: r.get(7)?,
                file_count: r.get(8)?,
                has_password: r.get::<_, i64>(9)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| e.to_string())?);
    }
    Ok(result)
}

pub fn add_files_to_category(path: &str, ids: &[i64], category: &str) -> Result<usize, String> {
    let mut conn = connect(path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut added = 0usize;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO File_Category_Relation(FileId, CategoryId) VALUES(?1,?2)
                 ON CONFLICT(FileId, CategoryId) DO NOTHING",
            )
            .map_err(|e| e.to_string())?;
        for id in ids {
            added += stmt.execute(params![id, category]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(added)
}

pub fn remove_files_from_category(path: &str, ids: &[i64], category: &str) -> Result<usize, String> {
    let mut conn = connect(path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut removed = 0usize;
    {
        let mut stmt = tx
            .prepare("DELETE FROM File_Category_Relation WHERE FileId=?1 AND CategoryId=?2")
            .map_err(|e| e.to_string())?;
        for id in ids {
            removed += stmt.execute(params![id, category]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(removed)
}

/// 某个文件当前归属的分类（id + 名称，按分类顺序）。
/// 右键菜单靠它决定要不要给出「从「X」中移除」——只进不出会让分类变成单向漏斗。
pub fn file_categories(path: &str, file_id: i64) -> Result<Vec<(String, String)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT c.Id, c.Name FROM File_Category_Relation r
               JOIN File_Category c ON c.Id = r.CategoryId
              WHERE r.FileId = ?1
              ORDER BY c.SortOrder, c.Name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![file_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// 分类下的文件列表。
pub fn category_files(
    path: &str,
    category: &str,
    keyword: &str,
    page: i64,
    size: i64,
    date_from: Option<&str>,
    date_to: Option<&str>,
    sort: Option<&str>,
    order: Option<&str>,
) -> Result<Page<FileItem>, String> {
    let conn = connect(path)?;
    let mut where_sql = String::from(
        " WHERE f.IsDeleted=0 AND f.Id IN (SELECT FileId FROM File_Category_Relation WHERE CategoryId = ?)",
    );
    let mut args: Vec<Value> = vec![Value::Text(category.to_string())];
    let kw = keyword.trim();
    if !kw.is_empty() {
        where_sql.push_str(" AND f.FileName LIKE ? ESCAPE '\\'");
        args.push(Value::Text(format!("%{}%", esc_like(kw))));
    }
    date_where(&mut where_sql, &mut args, date_from, date_to, "f.UpdateTime");
    excluded_where(&mut where_sql, &mut args, "f");
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM File_Index f{}", where_sql),
            params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .unwrap_or(0);

    let page = page.max(1);
    let size = size.clamp(1, 1000);
    let offset = (page - 1) * size;
    // 排序列在分类查询里带表别名 f
    let order_sql = match sort.map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some("size") => {
            if matches!(order.map(|v| v.trim()), Some("asc")) {
                "f.IsDirectory DESC, f.FileSize ASC, f.FileName COLLATE NOCASE"
            } else {
                "f.IsDirectory DESC, f.FileSize DESC, f.FileName COLLATE NOCASE"
            }
        }
        Some("time") => {
            if matches!(order.map(|v| v.trim()), Some("asc")) {
                "f.IsDirectory DESC, COALESCE(f.UpdateTime,'') ASC, f.Id ASC"
            } else {
                "f.IsDirectory DESC, COALESCE(f.UpdateTime,'') DESC, f.Id DESC"
            }
        }
        Some("name") => {
            if matches!(order.map(|v| v.trim()), Some("desc")) {
                "f.IsDirectory DESC, f.FileName COLLATE NOCASE DESC"
            } else {
                "f.IsDirectory DESC, f.FileName COLLATE NOCASE"
            }
        }
        _ => "f.IsDirectory DESC, f.FileName COLLATE NOCASE",
    };
    let sql = format!(
        "SELECT f.Id, f.FileName, f.Extension, f.CurrentPath, COALESCE(f.ParentPath,''), f.FileSize,
                f.CreateTime, f.UpdateTime, f.AccessTime, f.FileType, f.IsDirectory, COALESCE(f.Drive,'')
         FROM File_Index f{} ORDER BY {} LIMIT ? OFFSET ?",
        where_sql, order_sql
    );
    let mut query_args = args.clone();
    query_args.push(Value::Integer(size));
    query_args.push(Value::Integer(offset));
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params_from_iter(query_args.iter()), row_to_item)
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(Page { items, total, page, size })
}

// ---------------------------------------------------------------- 文件操作与密码

/// 按索引 Id 取真实路径，供重命名、删除、移动、复制使用。
pub fn paths_by_ids(path: &str, ids: &[i64]) -> Result<Vec<String>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let conn = connect(path)?;
    let marks = vec!["?"; ids.len()].join(",");
    let sql = format!("SELECT CurrentPath FROM File_Index WHERE Id IN ({})", marks);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let values: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|x| x as &dyn rusqlite::ToSql).collect();
    let rows = stmt
        .query_map(values.as_slice(), |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// 设置或清除分类密码；传 None 表示清除。
pub fn set_category_password(path: &str, id: &str, hash: Option<&str>) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE File_Category SET PasswordHash = ?2 WHERE Id = ?1",
        params![id, hash.unwrap_or("")],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn category_password_hash(path: &str, id: &str) -> Result<String, String> {
    let conn = connect(path)?;
    conn.query_row(
        "SELECT COALESCE(PasswordHash,'') FROM File_Category WHERE Id = ?1",
        params![id],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

pub fn set_source_password(path: &str, code: &str, hash: Option<&str>) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE Software_Source SET PasswordHash = ?2 WHERE Code = ?1",
        params![code, hash.unwrap_or("")],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn source_password_hash(path: &str, code: &str) -> Result<String, String> {
    let conn = connect(path)?;
    conn.query_row(
        "SELECT COALESCE(PasswordHash,'') FROM Software_Source WHERE Code = ?1",
        params![code],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- 受管文件类型

/// 取消勾选文件类型后，把该类型的索引记录清掉（只动索引，不碰磁盘上的文件）。
pub fn purge_unmanaged(path: &str, managed: &[String]) -> Result<usize, String> {
    if managed.is_empty() {
        return Ok(0);
    }
    let conn = connect(path)?;
    let marks = vec!["?"; managed.len()].join(",");
    let sql = format!(
        "DELETE FROM File_Index WHERE IsDirectory = 0 AND FileType NOT IN ({})",
        marks
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let values: Vec<&dyn rusqlite::ToSql> =
        managed.iter().map(|x| x as &dyn rusqlite::ToSql).collect();
    stmt.execute(values.as_slice()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- 配置


pub fn set_config_value(path: &str, key: &str, value: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "INSERT INTO System_Config(Key, Value, UpdatedAt) VALUES(?1,?2,?3)
         ON CONFLICT(Key) DO UPDATE SET Value=?2, UpdatedAt=?3",
        params![key, value, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}





#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, kind: &str, is_dir: bool) -> FileRow {
        FileRow {
            name: name.to_string(),
            ext: name.rsplit('.').next().unwrap_or("").to_string(),
            full: format!("C:\\tmp\\{}", name),
            parent: "C:\\tmp".to_string(),
            drive: "C".to_string(),
            size: 1,
            created: None,
            updated: None,
            accessed: None,
            kind: kind.to_string(),
            is_dir,
        }
    }

    #[test]
    fn purge_unmanaged_removes_unchecked_types_only() {
        let dir = std::env::temp_dir().join(format!("mwdc_db_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        upsert_files(
            &path,
            &[
                row("a.jpg", "image", false),
                row("b.docx", "word", false),
                row("c.psd", "design", false),
                row("tmp", "folder", true),
            ],
        )
        .unwrap();
        // 只勾选图片与文档：design 记录被清掉，文件夹始终保留
        let removed = purge_unmanaged(&path, &["image".to_string(), "word".to_string()]).unwrap();
        assert_eq!(removed, 1);
        let counts = counts(&path).unwrap();
        assert_eq!(counts.files, 2);
        assert_eq!(counts.folders, 1);
    }

    /// 单个后缀的过滤只藏它自己：过滤 cfg 之后，同类型的 md、txt 必须还在（设计文档 6.7.1）。
    /// 这条曾经因为 excluded_where 在整类过滤为空时提前 return 而整体失效。
    #[test]    fn single_ext_filter_keeps_other_same_type_files() {
        let dir = std::env::temp_dir().join(format!("mwdc_db_ext_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ext.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        upsert_files(
            &path,
            &[
                row("a.cfg", "document", false),
                row("b.md", "document", false),
                row("c.txt", "document", false),
            ],
        )
        .unwrap();

        set_excluded_types(Vec::new());
        set_excluded_exts(vec!["cfg".to_string()]);
        let page = list_files(
            &path, "", "all", "", None, 1, 100, None, None, None, None, Some(false),
        )
        .unwrap();
        let names: Vec<String> = page.items.iter().map(|i| i.file_name.clone()).collect();
        set_excluded_exts(Vec::new());

        assert!(
            names.iter().all(|n| !n.ends_with(".cfg")),
            "cfg 应该被过滤掉：{:?}",
            names
        );
        assert!(names.iter().any(|n| n == "b.md"), "md 不能被连带：{:?}", names);
        assert!(names.iter().any(|n| n == "c.txt"), "txt 不能被连带：{:?}", names);
    }

    /// 全文索引：中文子串能搜到，被标记删除的文件搜不到（设计文档 6.12）
    #[test]
    fn fulltext_matches_chinese_substring_and_skips_deleted() {
        let dir = std::env::temp_dir().join(format!("mwdc_db_ft_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ft.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        upsert_files(
            &path,
            &[row("设计文档.docx", "word", false), row("旧方案.txt", "document", false)],
        )
        .unwrap();
        let ids: Vec<i64> = {
            let conn = connect(&path).unwrap();
            let mut stmt = conn.prepare("SELECT Id FROM File_Index ORDER BY Id").unwrap();
            stmt.query_map([], |r| r.get::<_, i64>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        set_fulltext(&path, ids[0], "这是关于锻造工艺与生产管控的设计说明").unwrap();
        set_fulltext(&path, ids[1], "过期的锻造方案，已经废弃").unwrap();

        // 4 个字，走 FTS5 MATCH
        let hits = search_fulltext(&path, "锻造工艺", 10).unwrap();
        assert_eq!(hits.len(), 1, "中文子串应只命中第一份");
        assert!(hits[0].file.file_name.contains("设计文档"));

        // 2 个字，走 LIKE 回退
        let hits = search_fulltext(&path, "废弃", 10).unwrap();
        assert_eq!(hits.len(), 1);

        mark_deleted(&path, "C:\\tmp\\旧方案.txt").unwrap();
        let hits = search_fulltext(&path, "锻造", 10).unwrap();
        assert_eq!(hits.len(), 1, "已删除的文件不应出现在结果里");
        assert_eq!(pending_fulltext_files(&path, 10, 1 << 40, &["txt".into()], None).unwrap().len(), 0,
            "处理过的文件不再回到待处理队列");
    }

    /// 预热队列的两条硬要求（设计文档 6.12.2）：
    /// 1) 文件被改写（修改时间或大小变了）要重抽，不能一直搜旧正文；
    /// 2) 当前浏览目录优先，其次小文件优先。
    #[test]
    fn fulltext_repicks_changed_file_and_prefers_scope() {
        let dir = std::env::temp_dir().join(format!("mwdc_db_ft2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ft2.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();

        let mk = |name: &str, parent: &str, size: i64, updated: &str| FileRow {
            name: name.rsplit('\\').next().unwrap().to_string(),
            ext: name.rsplit('.').next().unwrap_or("").to_string(),
            full: format!("C:\\tmp\\{}", name),
            parent: parent.to_string(),
            drive: "C".to_string(),
            size,
            created: None,
            updated: Some(updated.to_string()),
            accessed: None,
            kind: "document".to_string(),
            is_dir: false,
        };
        upsert_files(
            &path,
            &[
                mk("a.txt", "C:\\tmp", 1, "2026-01-01 00:00:00"),
                mk("x\\b.txt", "C:\\tmp\\x", 9, "2026-06-01 00:00:00"),
            ],
        )
        .unwrap();

        let exts = vec!["txt".to_string()];
        // 小文件优先：a.txt 体积更小，排前面
        let pending = pending_fulltext_files(&path, 10, 1 << 40, &exts, None).unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending[0].1.ends_with("a.txt"), "小文件应先处理：{:?}", pending);

        for (id, _, _) in &pending {
            set_fulltext(&path, *id, "正文内容").unwrap();
        }
        assert_eq!(pending_fulltext_files(&path, 10, 1 << 40, &exts, None).unwrap().len(), 0);

        // 改写 a.txt：修改时间变了，必须重新排队
        upsert_files(&path, &[mk("a.txt", "C:\\tmp", 1, "2026-12-01 00:00:00")]).unwrap();
        let again = pending_fulltext_files(&path, 10, 1 << 40, &exts, None).unwrap();
        assert_eq!(again.len(), 1, "改过的文件要重抽：{:?}", again);
        assert!(again[0].1.ends_with("a.txt"));

        // 清掉状态后，指定当前目录，该目录下的文件排前面
        connect(&path).unwrap().execute("DELETE FROM File_Text_State", []).unwrap();
        let scoped = pending_fulltext_files(&path, 10, 1 << 40, &exts, Some("C:\\tmp\\x")).unwrap();
        assert_eq!(scoped.len(), 2);
        assert!(scoped[0].1.contains("\\x\\"), "当前目录优先：{:?}", scoped);
    }
}

#[cfg(test)]
mod software_tests {
    use super::*;

    fn row() -> SoftwareSourceRow {
        SoftwareSourceRow {
            code: "wechat".into(),
            name: "微信".into(),
            icon: "el-icon-chat-dot-round".into(),
            installed: true,
            install_path: "C:\\WeChat".into(),
            data_path: "C:\\Users\\u\\Documents\\WeChat Files".into(),
            manual: false,
            detected: true,
            note: String::new(),
            file_count: 0,
            has_password: false,
        }
    }

    #[test]
    fn manual_config_survives_detection() {
        let dir = std::env::temp_dir().join(format!("mwdc_soft_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();

        // 用户手动指定路径
        let mut manual = row();
        manual.data_path = "D:\\我的微信文件".into();
        save_software_source(&path, &manual, true).unwrap();

        // 自动探测给出另一个路径，不能覆盖手动值
        let mut detected = row();
        detected.data_path = "C:\\Users\\u\\Documents\\WeChat Files".into();
        apply_detection(&path, &detected).unwrap();

        let saved = get_software_sources(&path).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].data_path, "D:\\我的微信文件");
        assert!(saved[0].manual);
    }

    #[test]
    fn detection_applies_when_not_manual() {
        let dir = std::env::temp_dir().join(format!("mwdc_soft2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        apply_detection(&path, &row()).unwrap();
        let saved = get_software_sources(&path).unwrap();
        assert_eq!(saved[0].data_path, "C:\\Users\\u\\Documents\\WeChat Files");
        assert!(!saved[0].manual);
    }
}

#[cfg(test)]
mod source_files_tests {
    use super::*;

    fn item(full: &str) -> FileRow {
        FileRow {
            name: full.rsplit('\\').next().unwrap_or("x").to_string(),
            ext: "jpg".to_string(),
            full: full.to_string(),
            parent: full.rsplit_once('\\').map(|(p, _)| p.to_string()).unwrap_or_default(),
            drive: "C".to_string(),
            size: 1,
            created: None,
            updated: Some("2026-12-10 09:00:00".to_string()),
            accessed: None,
            kind: "image".to_string(),
            is_dir: false,
        }
    }

    #[test]
    fn source_files_filters_by_data_path_prefix() {
        let dir = std::env::temp_dir().join(format!("mwdc_src_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        upsert_files(
            &path,
            &[item("C:\\wx\\a.jpg"), item("C:\\wx\\sub\\b.jpg"), item("C:\\other\\c.jpg")],
        )
        .unwrap();
        let row = SoftwareSourceRow {
            code: "wechat".into(),
            name: "微信".into(),
            icon: String::new(),
            installed: true,
            install_path: String::new(),
            data_path: "C:\\wx".into(),
            manual: true,
            detected: false,
            note: String::new(),
            file_count: 0,
            has_password: false,
        };
        save_software_source(&path, &row, true).unwrap();
        let page = source_files(&path, "wechat", 1, 100, None, None, None, None, "").unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 2);
        // 计数与列表口径一致
        assert_eq!(count_under(&path, "C:\\wx").unwrap(), 2);
        // 日期区间含端点：只给结束日时按单边区间过滤
        let all_days = source_files(&path, "wechat", 1, 100, None, Some("2999-12-31"), None, None, "").unwrap();
        assert_eq!(all_days.total, 2);
        let same_day = source_files(&path, "wechat", 1, 100, Some("2026-12-10"), Some("2026-12-10"), None, None, "").unwrap();
        assert_eq!(same_day.total, 2);
        let none = source_files(&path, "wechat", 1, 100, Some("2999-01-01"), None, None, None, "").unwrap();
        assert_eq!(none.total, 0);
        let next_day = source_files(&path, "wechat", 1, 100, Some("2026-12-11"), None, None, None, "").unwrap();
        assert_eq!(next_day.total, 0);
    }
}

/// 删除某个自定义类型时清理它名下的索引记录（只删索引，不动磁盘）。
pub fn purge_type(path: &str, code: &str) -> Result<usize, String> {
    let conn = connect(path)?;
    conn.execute("DELETE FROM File_Index WHERE FileType = ?1", params![code])
        .map_err(|e| e.to_string())
}

/// 改过某个分类的后缀表之后，把已入库记录重新归位（设计文档 6.7）。
/// 两步走：先把这一类的记录全部退回 other，再按新后缀表一条条认回来。
/// 只动这一个分类，别的分类与磁盘文件都不碰。
pub fn rekind_type(path: &str, code: &str, exts: &[String]) -> Result<usize, String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE File_Index SET FileType = 'other' WHERE FileType = ?1 AND IsDirectory = 0",
        params![code],
    )
    .map_err(|e| e.to_string())?;
    let mut restored = 0;
    for ext in exts {
        let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        if ext.is_empty() {
            continue;
        }
        restored += conn
            .execute(
                "UPDATE File_Index SET FileType = ?1 WHERE lower(Extension) = ?2 AND IsDirectory = 0",
                params![code, ext],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(restored)
}

// ---------------- 内容哈希与重复文件（设计文档 6.10） ----------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct HashStatus {
    pub total: i64,
    pub quick_done: i64,
    pub full_done: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HashBatch {
    pub quick: i64,
    pub full: i64,
    pub pending: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub count: i64,
    pub total_size: i64,
    pub keep_id: i64,
    pub items: Vec<FileItem>,
}

/// 第一级：待算 QuickHash 的文件（大文件优先，用户最想先看清哪些大文件重复）
pub fn pending_quick_hash_files(
    path: &str,
    limit: i64,
    max_bytes: i64,
) -> Result<Vec<(i64, String, i64)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT Id, CurrentPath, FileSize FROM File_Index
             WHERE IsDeleted = 0 AND IsDirectory = 0 AND FileSize > 0 AND FileSize <= ?1
               AND (QuickHash IS NULL OR QuickHash = '')
             ORDER BY FileSize DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![max_bytes, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

/// 第二级：只对“同一 QuickHash 出现两次以上”的组算全文 MD5，避免全盘读文件
pub fn pending_full_hash_files(
    path: &str,
    limit: i64,
    max_bytes: i64,
) -> Result<Vec<(i64, String, i64)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT f.Id, f.CurrentPath, f.FileSize FROM File_Index f
             WHERE f.IsDeleted = 0 AND f.IsDirectory = 0 AND f.FileSize > 0 AND f.FileSize <= ?1
               AND (f.Hash IS NULL OR f.Hash = '')
               AND f.QuickHash IS NOT NULL AND f.QuickHash <> ''
               AND (SELECT COUNT(*) FROM File_Index g
                    WHERE g.QuickHash = f.QuickHash AND g.IsDeleted = 0) > 1
             ORDER BY f.FileSize DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![max_bytes, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

pub fn set_quick_hash(path: &str, id: i64, hash: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE File_Index SET QuickHash = ?2 WHERE Id = ?1",
        params![id, hash],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn set_file_hash(path: &str, id: i64, hash: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute(
        "UPDATE File_Index SET Hash = ?2, HashTime = datetime('now','localtime') WHERE Id = ?1",
        params![id, hash],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn hash_status(path: &str) -> Result<HashStatus, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT COUNT(*),
                    SUM(CASE WHEN QuickHash IS NOT NULL AND QuickHash <> '' THEN 1 ELSE 0 END),
                    SUM(CASE WHEN Hash IS NOT NULL AND Hash <> '' THEN 1 ELSE 0 END)
             FROM File_Index WHERE IsDeleted = 0 AND IsDirectory = 0 AND FileSize > 0",
        )
        .map_err(|e| e.to_string())?;
    let status = stmt
        .query_row([], |r| {
            Ok(HashStatus {
                total: r.get::<_, i64>(0)?,
                quick_done: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                full_done: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(status)
}

/// 重复分组：只按全文 Hash 分组，体积从大到小
pub fn duplicate_groups(path: &str, limit: i64) -> Result<Vec<DuplicateGroup>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT Hash, COUNT(*) AS c, SUM(FileSize) AS s FROM File_Index
             WHERE IsDeleted = 0 AND IsDirectory = 0 AND Hash IS NOT NULL AND Hash <> ''
             GROUP BY Hash HAVING c > 1 ORDER BY s DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let groups: Vec<(String, i64, i64)> = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let mut out = Vec::new();
    for (hash, count, total_size) in groups {
        let sql = format!(
            "SELECT {} FROM File_Index WHERE Hash = ?1 AND IsDeleted = 0
             ORDER BY COALESCE(UpdateTime,'') DESC, COALESCE(CurrentPath,'') ASC",
            FILE_COLUMNS
        );
        let mut item_stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let items = item_stmt
            .query_map(params![hash], row_to_item)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let keep_id = items.first().map(|i| i.id).unwrap_or(0);
        out.push(DuplicateGroup {
            hash,
            count,
            total_size,
            keep_id,
            items,
        });
    }
    Ok(out)
}

/// 版本链的候选行：两阶段取数（设计文档 6.11.1）。
/// 一、只取 Id / 文件名 / 扩展名三列，算出“基名 + 扩展名”出现两次以上的键；
/// 二、只对命中的 Id 逐条取完整记录，没参与任何版本组的文件一条详情都不读。
/// 老实现一次读五万行完整记录并整份序列化，文件多的库会把界面拖死。
pub fn version_candidate_rows(path: &str, max_scan: i64) -> Result<Vec<(FileItem, String)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT Id, FileName, Extension FROM File_Index
             WHERE IsDeleted = 0 AND IsDirectory = 0 AND FileName <> ''
             ORDER BY FileName ASC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let light = stmt
        .query_map(params![max_scan], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;

    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut keyed: Vec<(i64, String)> = Vec::with_capacity(light.len());
    for (id, name, ext) in light {
        let (stem, _) = crate::versions::split_version(&name);
        let key = format!("{}|{}", stem.to_lowercase(), ext.to_ascii_lowercase());
        *counts.entry(key.clone()).or_insert(0) += 1;
        keyed.push((id, key));
    }
    let ids: Vec<i64> = keyed
        .into_iter()
        .filter(|(_, key)| counts.get(key).copied().unwrap_or(0) >= 2)
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let sql = format!(
        "SELECT {}, COALESCE(Hash,'') FROM File_Index WHERE Id = ?1",
        FILE_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Ok(pair) = stmt.query_row(params![id], |r| {
            Ok((row_to_item(r)?, r.get::<_, String>(12)?))
        }) {
            out.push(pair);
        }
    }
    Ok(out)
}

/// 同名 / 历史版本索引的原料：只取 Id、文件名、扩展名三列（设计文档 6.11.3）。
/// 全库扫一遍也只是一个紧凑的 Id 表，不读详情、不读哈希。
pub fn sibling_rows(path: &str) -> Result<Vec<(i64, String, String)>, String> {
    let conn = connect(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT Id, FileName, Extension FROM File_Index
             WHERE IsDeleted = 0 AND IsDirectory = 0 AND FileName <> ''",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// 按 Id 批量取完整记录：索引命中后只补这一小撮的详情（设计文档 6.11.3）。
pub fn files_by_ids(path: &str, ids: &[i64]) -> Result<Vec<FileItem>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let conn = connect(path)?;
    let sql = format!("SELECT {} FROM File_Index WHERE Id = ?1", FILE_COLUMNS);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Ok(item) = stmt.query_row(params![id], row_to_item) {
            out.push(item);
        }
    }
    Ok(out)
}

/// 同名文件：按文件名（忽略大小写）在整个索引里找，右键“查看同名文件”用（设计文档 3.5.2）。
/// 只查索引一层，不逐盘重扫；这个文件自己不列进去。
pub fn files_with_same_name(path: &str, file_id: i64, limit: i64) -> Result<Vec<FileItem>, String> {
    let conn = connect(path)?;
    let name: String = conn
        .query_row(
            "SELECT FileName FROM File_Index WHERE Id = ?1",
            params![file_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if name.trim().is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {} FROM File_Index
         WHERE IsDeleted = 0 AND IsDirectory = 0 AND Id <> ?2 AND lower(FileName) = lower(?1)
         ORDER BY UpdateTime DESC LIMIT ?3",
        FILE_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![name, file_id, limit], row_to_item)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

// ---------------- 全文检索（设计文档 6.12） ----------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct FulltextStatus {
    pub total: i64,
    pub done: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FulltextHit {
    pub file: FileItem,
    pub snippet: String,
}

/// 待抽取文本的文件：受支持的扩展名、未超过体积上限、状态表里没有记录，
/// 或者记录里的修改时间/大小与索引不一致（说明文件被改写过，要重抽）。
/// 排序按设计文档 6.12.2：当前浏览目录优先，其次小文件优先（先把覆盖率做上去），最后新的优先。
pub fn pending_fulltext_files(
    path: &str,
    limit: i64,
    max_bytes: i64,
    exts: &[String],
    scope: Option<&str>,
) -> Result<Vec<(i64, String, String)>, String> {
    if exts.is_empty() {
        return Ok(Vec::new());
    }
    let conn = connect(path)?;
    let scope = scope.map(|s| s.trim_end_matches('\\').to_string()).unwrap_or_default();
    let placeholders = (0..exts.len())
        .map(|i| format!("?{}", i + 5))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT f.Id, f.CurrentPath, f.Extension FROM File_Index f
         LEFT JOIN File_Text_State s ON s.FileId = f.Id
         WHERE f.IsDeleted = 0 AND f.IsDirectory = 0 AND f.FileSize > 0 AND f.FileSize <= ?1
           AND f.Extension IN ({})
           AND (s.FileId IS NULL
                OR COALESCE(s.UpdateTime, '') <> COALESCE(f.UpdateTime, '')
                OR s.FileSize <> f.FileSize
                OR COALESCE(s.TextVersion, 0) < {})
         ORDER BY CASE WHEN ?2 <> '' AND f.CurrentPath LIKE ?3 THEN 0 ELSE 1 END,
                  f.FileSize ASC, COALESCE(f.UpdateTime, '') DESC
         LIMIT ?4",
        placeholders,
        TEXT_VERSION
    );
    let like_scope = format!("{}\\%", scope);
    let mut args: Vec<Value> = vec![
        Value::Integer(max_bytes),
        Value::Text(scope),
        Value::Text(like_scope),
        Value::Integer(limit),
    ];
    for ext in exts {
        args.push(Value::Text(ext.clone()));
    }
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

/// 正文抽取规则的版本号。规则本身变了（比如 4.0.5 改成按段落落库）就 +1，
/// 老记录会自动排进重抽队列，只重抽正文，不动索引。
pub const TEXT_VERSION: i64 = 2;

/// 写状态时带上“这一版正文对应的修改时间与大小”，供下一轮判断是否需要重抽
fn stamp_state(conn: &rusqlite::Connection, id: i64, chars: i64) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO File_Text_State (FileId, Chars, UpdateTime, FileSize, TextVersion)
         SELECT ?1, ?2, COALESCE(UpdateTime, ''), FileSize, ?3 FROM File_Index WHERE Id = ?1",
        params![id, chars, TEXT_VERSION],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 写入正文。同一文件重复写入先删旧行，避免虚表里出现两份。
pub fn set_fulltext(path: &str, id: i64, content: &str) -> Result<(), String> {
    let conn = connect(path)?;
    conn.execute("DELETE FROM FT_Text WHERE FileId = ?1", params![id])
        .map_err(|e| e.to_string())?;
    if !content.is_empty() {
        conn.execute(
            "INSERT INTO FT_Text (Content, FileId) VALUES (?2, ?1)",
            params![id, content],
        )
        .map_err(|e| e.to_string())?;
    }
    stamp_state(&conn, id, content.chars().count() as i64)
}

/// 抽取失败或空文本：只记状态，不再重试。
pub fn mark_fulltext_skipped(path: &str, id: i64) -> Result<(), String> {
    let conn = connect(path)?;
    stamp_state(&conn, id, 0)
}

/// 命中上下文里的一段正文
#[derive(Debug, Clone, serde::Serialize)]
pub struct ContextPara {
    pub text: String,
    pub hit: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FulltextContext {
    pub paras: Vec<ContextPara>,
    /// 第一段命中段在全文里的序号（用于显示“第 N 段 / 共 M 段”）
    pub hit_index: Option<usize>,
    pub total: usize,
    pub truncated_start: bool,
    pub truncated_end: bool,
}

/// 按段落取某文件正文里“命中段 ± radius 段”。正文按段落（\n）落库，
/// 所以这里只要切段、找命中、开窗口，不用回磁盘重扫。
pub fn fulltext_context(
    path: &str,
    id: i64,
    keyword: &str,
    radius: usize,
) -> Result<FulltextContext, String> {
    let conn = connect(path)?;
    let content: Option<String> = conn
        .query_row(
            "SELECT Content FROM FT_Text WHERE FileId = ?1 LIMIT 1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let content = content.unwrap_or_default();
    let paras: Vec<&str> = content
        .split('\n')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let total = paras.len();
    let needle = keyword.trim().to_lowercase();
    let hit_index = if needle.is_empty() {
        Some(0)
    } else {
        paras
            .iter()
            .position(|p| p.to_lowercase().contains(&needle))
    };
    let center = hit_index.unwrap_or(0);
    let start = center.saturating_sub(radius);
    let end = (center + radius + 1).min(total);
    let out = (start..end)
        .map(|i| ContextPara {
            text: paras[i].to_string(),
            hit: hit_index.map(|h| h == i).unwrap_or(false),
        })
        .collect();
    Ok(FulltextContext {
        paras: out,
        hit_index,
        total,
        truncated_start: center > radius,
        truncated_end: center + radius + 1 < total,
    })
}

pub fn fulltext_status(
    path: &str,
    exts: &[String],
    scope: Option<&str>,
    max_bytes: i64,
) -> Result<FulltextStatus, String> {    if exts.is_empty() {
        return Ok(FulltextStatus { total: 0, done: 0 });
    }
    let conn = connect(path)?;
    let placeholders = (0..exts.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(",");
    let scope = scope.map(|s| s.trim_end_matches('\\').to_string()).unwrap_or_default();
    // 分母只统计「预热管线真会处理」的文件：支持的类型 + 非空 + 不超过大小上限。
    // 之前没把大小上限算进来，超过上限的文件永远排在队列外，
    // 分母里却一直站着，进度就卡在 99% 上不去。
    let sql = format!(
        "SELECT COUNT(*), SUM(CASE WHEN EXISTS (
                              SELECT 1 FROM File_Text_State s WHERE s.FileId = f.Id
                                AND COALESCE(s.UpdateTime, '') = COALESCE(f.UpdateTime, '')
                                AND s.FileSize = f.FileSize
                                AND COALESCE(s.TextVersion, 0) >= {})
                            THEN 1 ELSE 0 END)
         FROM File_Index f
         WHERE f.IsDeleted = 0 AND f.IsDirectory = 0 AND f.FileSize > 0
           AND f.Extension IN ({})",
        TEXT_VERSION,
        placeholders
    );
    let mut args: Vec<Value> = exts.iter().map(|e| Value::Text(e.clone())).collect();
    let mut sql_with_scope = sql;
    if max_bytes > 0 {
        sql_with_scope.push_str(&format!(" AND f.FileSize <= ?{}", args.len() + 1));
        args.push(Value::Integer(max_bytes));
    }
    if !scope.is_empty() {
        sql_with_scope.push_str(&format!(
            " AND f.CurrentPath LIKE ?{}",
            args.len() + 1
        ));
        args.push(Value::Text(format!("{}\\%", scope)));
    }
    let mut stmt = conn.prepare(&sql_with_scope).map_err(|e| e.to_string())?;
    let status = stmt
        .query_row(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(FulltextStatus {
                total: r.get::<_, i64>(0)?,
                done: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(status)
}

/// 最近 `minutes` 分钟内成功写过正文的文件数。用来估算预热速度（条/分钟），
/// 从而给出「还剩多久」。用 IndexedAt（写入时由列默认值自动打时间戳）判断，
/// 不依赖进程内计时，重启后也能算得出来。
pub fn recent_state_count(path: &str, minutes: i64) -> Result<i64, String> {
    let minutes = minutes.clamp(1, 1440);
    with_conn(path, |conn| {
        conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM File_Text_State
                  WHERE IndexedAt >= datetime('now','localtime','-{} minutes')",
                minutes
            ),
            [],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())
    })
}

fn like_snippet(content: &str, query: &str) -> String {    let lower_content = content.to_lowercase();
    let lower_query = query.to_lowercase();
    match lower_content.find(&lower_query) {
        Some(byte_pos) => {
            // 命中位置往前退 40 个字符，前后各取 80 个字符（界面上再按关键字截到 40 字以上）
            let start_chars = content[..byte_pos].chars().count().saturating_sub(40);
            let text: String = content.chars().skip(start_chars).take(160).collect();
            text.replace('\n', " ").replace('\r', " ").trim().to_string()
        }
        None => content.chars().take(160).collect::<String>().replace('\n', " "),
    }
}

/// 全文搜索：3 个字符以上走 FTS5 MATCH（trigram 天然支持中文子串），更短的走 LIKE 子串。
pub fn search_fulltext(path: &str, query: &str, limit: i64) -> Result<Vec<FulltextHit>, String> {
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let conn = connect(path)?;
    let limit = limit.clamp(1, 200);
    if text.chars().count() >= 3 {
        // trigram 分词器下 1 个 token ≈ 1 个字，这里要 80 个 token，
        // 才够界面上截出「关键字前后各 24 字」的完整片段（原来 18 太短，只剩半句）
        let sql = format!(
            "SELECT {}, snippet(FT_Text, 0, '', '', '…', 200) FROM FT_Text
             JOIN File_Index f ON f.Id = FT_Text.FileId
             WHERE FT_Text MATCH ?1 AND f.IsDeleted = 0
             ORDER BY bm25(FT_Text) LIMIT ?2",
            FILE_COLUMNS
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        // MATCH 查询串整体加双引号，用户输入的 - * : 之类不会被当成语法
        let pattern = format!("\"{}\"", text.replace('"', "\"\""));
        let hits = stmt
            .query_map(params![pattern, limit], |r| {
                Ok(FulltextHit {
                    file: row_to_item(r)?,
                    snippet: r.get::<_, String>(12)?.replace('\n', " ").replace('\r', " "),
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        return Ok(hits);
    }
    // 短查询：trigram 至少 3 个字符才建索引，这里退回子串扫描，只在小范围里做
    let sql = format!(
        "SELECT {}, COALESCE(Content, '') FROM FT_Text
         JOIN File_Index f ON f.Id = FT_Text.FileId
         WHERE Content LIKE ?1 AND f.IsDeleted = 0 LIMIT ?2",
        FILE_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let pattern = format!("%{}%", esc_like(text));
    let hits = stmt
        .query_map(params![pattern, limit], |r| {
            let content = r.get::<_, String>(12)?;
            Ok(FulltextHit {
                file: row_to_item(r)?,
                snippet: like_snippet(&content, text),
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(hits)
}

/// 索引里已经标记删除的文件，把它的正文与状态一起清掉。
pub fn prune_fulltext(path: &str) -> Result<usize, String> {
    let conn = connect(path)?;
    let removed = conn
        .execute(
            "DELETE FROM FT_Text WHERE FileId IN (SELECT Id FROM File_Index WHERE IsDeleted = 1)",
            [],
        )
        .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM File_Text_State WHERE FileId NOT IN (SELECT Id FROM File_Index)",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(removed)
}

#[cfg(test)]
mod remove_root_tests {
    use super::*;

    fn row(full: &str) -> FileRow {
        FileRow {
            name: full.rsplit('\\').next().unwrap_or(full).to_string(),
            ext: "txt".into(),
            full: full.to_string(),
            parent: full.rsplit_once('\\').map(|(p, _)| p.to_string()).unwrap_or_default(),
            drive: "D".into(),
            size: 3,
            created: None,
            updated: None,
            accessed: None,
            kind: "document".into(),
            is_dir: false,
        }
    }

    /// 移除扫描范围：范围行停用、该范围索引清空，
    /// 挂在 FileId 上的全文/预热/分类关系不能留下孤儿（设计文档 6.13）
    #[test]
    fn remove_root_clears_index_and_attachments() {
        let dir = std::env::temp_dir().join(format!("mwdc_db_rm_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rm.db").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        initialize(&path).unwrap();
        add_root(&path, "D:\\Gone").unwrap();
        add_root(&path, "D:\\Kept").unwrap();
        upsert_files(
            &path,
            &[row("D:\\Gone\\a.txt"), row("D:\\Gone\\sub\\b.txt"), row("D:\\Kept\\c.txt")],
        )
        .unwrap();
        let ids: Vec<(i64, String)> = {
            let conn = connect(&path).unwrap();
            let mut stmt = conn
                .prepare("SELECT Id, CurrentPath FROM File_Index ORDER BY Id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let gone_ids: Vec<i64> = ids
            .iter()
            .filter(|(_, p)| p.starts_with("D:\\Gone"))
            .map(|(id, _)| *id)
            .collect();
        let kept_id = ids
            .iter()
            .find(|(_, p)| p.starts_with("D:\\Kept"))
            .map(|(id, _)| *id)
            .unwrap();
        for id in &gone_ids {
            set_fulltext(&path, *id, "被移除目录的正文").unwrap();
        }
        set_fulltext(&path, kept_id, "保留目录的正文").unwrap();

        remove_root(&path, "D:\\Gone").unwrap();

        let kept: Vec<String> = {
            let conn = connect(&path).unwrap();
            let mut stmt = conn.prepare("SELECT CurrentPath FROM File_Index").unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(kept, vec!["D:\\Kept\\c.txt".to_string()], "只清被移除范围");

        let enabled = {
            let conn = connect(&path).unwrap();
            conn.query_row(
                "SELECT Enabled FROM Scan_Root WHERE Path='D:\\Gone'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!(enabled, 0, "移除后该范围应停用");

        let orphan_text: i64 = {
            let conn = connect(&path).unwrap();
            conn.query_row("SELECT COUNT(*) FROM FT_Text", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(orphan_text, 1, "全文索引只应剩保留目录那一条");
        let orphan_state: i64 = {
            let conn = connect(&path).unwrap();
            conn.query_row("SELECT COUNT(*) FROM File_Text_State", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(orphan_state, 1, "预热状态只应剩保留目录那一条");
        let _ = std::fs::remove_file(&path);
    }
}


