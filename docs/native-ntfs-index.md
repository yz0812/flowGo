# Windows 原生文件名索引

新配置首次启动会检索可读取的本机固定磁盘。已有配置、手动关闭、撤销的范围和安全模式保持原样。想切换到全盘索引时，可在「设置 → 文件索引」撤销不再需要的目录，列表为空时点击「开启全盘扫描」。保留自定义范围时，可逐个添加未覆盖的盘符，并打开「使用 NTFS 增量日志」。

## 如何建立和更新索引

1. 确认每个盘符的目录身份和读取权限。首次建库最多同时处理两个卷。单独选择的文件夹仍然使用目录遍历和变更通知。
2. 整卷通过 [ntfs-reader 0.6.0](https://docs.rs/crate/ntfs-reader/0.6.0) 的 MftScan 分块读取 NTFS 主文件表，按含序列号的父文件引用重建路径。只发布可从卷根到达、通过普通访问检查且未被排除的项目。硬链接按各自路径处理。跳过重解析点、卷根回收站、系统卷信息、应用私有目录和用户排除项。
3. 未取得卷读取权限、卷不支持 MFT 或记录无效时使用普通目录枚举。应用不会申请提权、安装系统服务或创建 USN 日志。默认索引文件名和元数据，不读取文件正文。
4. 建库前记录 USN 起点，建库后追赶扫描期间的变化。能连续读取日志时，后台在空闲循环中约每秒检查一次卷日志位置。普通权限下的变更记录可缺少文件名，程序按父目录编号重新枚举受影响的目录，扫描新子树并移除过期路径。目录移动、无效日志和身份变更需要重新核对。仅在无法建立连续检查点时，整盘回退到每 15 分钟核对一次。可随时手动重建。
5. [imbl 的 OrdMap](https://docs.rs/imbl/7.1.0/imbl/) 在各代快照之间共享未变的树节点。索引仍按完整相对路径存储。缓存使用 [flate2](https://docs.rs/flate2/) 流式 gzip，兼容旧 JSON，磁盘上限 256 MiB，解压上限 1 GiB。首次提交保存基线，包含整卷的后续变更在 120 秒内合并写入。重启时先检查授权范围、目录身份和快照校验值，再从缓存游标补齐变更。游标失效、缓存超限或日志不可用时可能需要重新建库。

## 验证

在 Windows 上，从仓库根目录执行以下命令。

```powershell
cargo test --locked --workspace
cargo test --locked -p flowgo-files --lib probe_current_volume -- --ignored --nocapture
cargo test --locked -p flowgo-files --lib probe_unprivileged_volume_replay -- --ignored
cargo test --locked -p flowgo-files --lib probe_drive_controller_restart -- --ignored
cargo run --locked -p flowgo-files --example events -- journal
```

真实卷探测使用当前进程权限。第一项卷探测分别报告原始卷访问被拒绝或 MFT 路径校验成功。后两项要求可读的 NTFS 日志。控制器探测从实际盘符开始，逐层排除测试目录以外的同级路径，检查首次构建、运行中新增、停机改名、重启追赶和删除。测试结果不能用于推断整盘扫描耗时或峰值内存。

实现位于 crates/flowgo-files/src/engine 下的 mft.rs、volume.rs、incremental.rs 和 cache.rs。运行时不使用 Everything、其 SDK 或任何外部索引服务。
