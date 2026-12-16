# Windows 原生文件名索引

每次启动（索引已开启）或重新启用索引时，程序自动扫描全部可读的本机固定磁盘，按盘符分配别名（如 @f）。旧版自选目录范围将由盘符列表替代，保留排除规则和索引开关。安全模式下不扫描。

## 如何建立和更新索引

1. 确认每个盘符的目录身份和读取权限。首次建库最多同时处理两个卷。
2. 整卷通过 [ntfs-reader 0.6.0](https://docs.rs/crate/ntfs-reader/0.6.0) 的 MftScan 分块读取 NTFS 主文件表，按含序列号的父文件引用重建路径。只发布可从卷根到达且未被排除的项目。硬链接按各自路径处理。跳过重解析点、卷根回收站、系统卷信息、应用私有目录和用户排除项；拥有 `$STANDARD_INFORMATION` 的记录直接复用 MFT 属性而无需逐个再调 Win32 元数据查询。
3. 未取得卷读取权限、卷不支持 MFT 或记录无效时使用普通目录枚举。默认以普通用户权限运行，不安装系统服务或强行提权；若用户在「设置 → 常规」主动启用管理员权限并以管理员身份重启，则自动切换到特权 `$MFT` 与带文件名 `FSCTL_READ_USN_JOURNAL` 增量快路径。默认索引文件名和元数据，不读取文件正文。
4. 建库前记录 USN 起点，建库后追赶扫描期间的变化。能连续读取日志时，后台在空闲循环中每 3 秒检查一次卷日志位置：在管理员权限下优先读取带文件名的完整 USN 记录，在内存中直接按路径增删改（免去整父目录枚举）；普通权限下按父目录编号增量枚举并容错跳过受保护或已消失的临时目录。仅在无法建立连续检查点时，整盘回退到每 60 分钟核对一次。可随时手动重建。
5. 重启时检查授权范围、目录身份和清单与段文件校验值，再从缓存游标补齐变更。游标失效、缓存超限或日志不可用时可能需要重新建库。缓存使用 v2 格式：清单文件 `file-index-v1.cache` 记录范围、检查点、历史与校验摘要，每个非空卷独立保存为 `file-index-v2/vol-*.seg` 不可变二进制段文件（单段上限 1 GiB）；启动遇到旧版 v1 缓存时直接丢弃并触发重建。整卷索引首次提交时直接流式写入段文件，后续增删改写入轻量内存 delta 层；单卷 delta 超过 25,000 条时仅重写该超阈值卷的段文件，未超阈值的兄弟卷保留原 `.seg` 及其对应检查点直到定期合并窗口。

## 索引内存与磁盘结构

- 常驻进程只保留每块的起始路径索引（每块 1,024 条）、1/256 稀疏目录编号与 trigram 栅栏表及当前增量 delta；文件名称、路径块、37 字节元数据列、目录 FRN 表和块级 trigram 倒排表全部留在 `.seg` 磁盘段中，通过 `FileExt::seek_read` 按需读取并由 Windows 系统文件缓存托管热页。
- 路径块按组件字典序前端压缩编码；元数据列仅在需要大小/时间筛选、排序或确认命中后才按行或按块读取；含 3 字节及以上小写字面量、扩展名或单汉字的查询先查块级 trigram 倒排跳过无关磁盘块，USN 父目录编号反查直接二分读取目录 FRN 表，不再在堆上常驻 `Parents::dirs`。
- 小型内存快照（如单元测试或目录回退路径）仍沿用写时复制目录树 `Memory(Arc<Dir>)`，与 `Disk(Arc<DiskSnapshot>)` 对外共享统一的 `Snapshot` 接口。

## 验证

在 Windows 上，从仓库根目录执行以下命令。

```powershell
cargo test --locked --workspace
cargo test --locked -p flowgo-files --lib probe_current_volume -- --ignored --nocapture
cargo test --locked -p flowgo-files --lib probe_unprivileged_volume_replay -- --ignored
cargo test --locked -p flowgo-files --lib probe_drive_controller_restart -- --ignored
cargo run --locked -p flowgo-files --example events -- journal
```

用同一份缓存比较优化前后的堆内存、打开耗时与搜索命中数。探针支持直接打开 v2 索引目录，或先通过 `--convert` 将 v1 缓存转换到临时目录再独立进程测量工作集与私有提交量。探针不启动桌面、不扫描磁盘，也不验证缓存授权，因此测量结果仅适用于索引数据结构。

```powershell
cargo run --locked --release -p flowgo-files --example memory_probe -- --convert "<v1缓存路径>" "<临时v2目录>"
cargo run --locked --release -p flowgo-files --example memory_probe -- "<临时v2目录>"
```

真实卷探测使用当前进程权限。第一项卷探测分别报告原始卷访问被拒绝或 MFT 路径校验成功。后两项要求可读的 NTFS 日志。控制器探测从实际盘符开始，逐层排除测试目录以外的同级路径，检查首次构建、运行中新增、停机改名、重启追赶和删除。测试结果不能用于推断整盘扫描耗时或峰值内存。

实现位于 `crates/flowgo-files/src/disk/` 与 `crates/flowgo-files/src/engine/` 下的 mft.rs、volume.rs、incremental.rs 和 cache.rs。运行时不使用 Everything、其 SDK 或任何外部索引服务。
