//! Fixed destinations from https://learn.microsoft.com/windows/apps/develop/launch/launch-settings
//! Keep unsupported hardware features (e.g. battery, graphics and touchpad)
//! searchable via their parent pages. No action, enrollment or parameterized URIs.
use super::Page;

pub(super) const BASE: &[Page] = &[
    // 通用和时间语言
    (
        "ms-settings:",
        "Windows 设置",
        "Windows Settings 系统设置 电脑设置 打开系统设置 windows设置 win设置 win+i",
    ),
    (
        "ms-settings:keyboard-advanced",
        "输入法设置",
        "Advanced keyboard settings 输入法 默认输入法 设置默认输入法 修改默认输入法 切换输入法 输入法切换 输入法切换快捷键 高级键盘设置 语言栏 输入法快捷键 改输入法快捷键 切换键盘 中英文切换 切换中英文 切换语言 input method ime shurufa srf",
    ),
    (
        "ms-settings:typing",
        "键入设置",
        "Typing settings 键盘设置 文本建议 自动更正 自动纠错 拼写检查 多语言文本建议 打字建议 触摸键盘",
    ),
    (
        "ms-settings:regionlanguage",
        "语言和区域",
        "Language & region 添加输入法 删除输入法 安装输入法 卸载输入法 更换输入法 输入法列表 管理输入法 键盘布局 添加键盘 删除键盘 显示语言 系统语言 改语言 微软输入法 语言包 下载语言包 地区 区域设置 修改区域格式 添加微软拼音 安装微软拼音 添加微软五笔 微软拼音输入法 微软五笔输入法 候选词设置 输入法候选词 拼音输入法设置 五笔输入法设置 设置双拼 配置五笔 添加拼音输入法 安装五笔输入法 配置拼音词库 Microsoft Pinyin/Wubi",
    ),
    (
        "ms-settings:dateandtime",
        "日期和时间",
        "Date & time 时间 日期 时区 时钟 校时 时间同步 同步时间 同步系统时间 时间设置 修改时间 系统时间 时间和日期 时间和语言 调时间 改时间 调整时间 设置时间 调时钟 对时 时间不准 自动设置时间 改日期 调日期 改时区 切换时区 夏令时 time zone timezone clock shijian sj",
    ),
    (
        "ms-settings:speech",
        "语音设置",
        "Speech settings 语音语言 语音包 文字转语音 文本转语音 朗读声音 语音合成 tts",
    ),
    // 系统
    (
        "ms-settings:display",
        "显示设置",
        "Display settings 分辨率 改分辨率 调分辨率 屏幕分辨率 亮度 调亮度 调节亮度 屏幕亮度 调暗 调亮 缩放 缩放比例 屏幕缩放 dpi 多显示器 多屏 分屏 双屏 扩展屏 主显示器 设置主屏 屏幕方向 屏幕设置 显示器 HDR 打开HDR HDR设置 显卡设置 图形设置 图形首选项 独显 gpu graphics",
    ),
    (
        "ms-settings:nightlight",
        "夜间模式",
        "Night light 夜间模式设置 护眼模式 护眼 防蓝光 蓝光过滤 屏幕色温 色温 调色温 调节色温 调屏幕色温 屏幕发黄 开夜间模式 关夜间模式",
    ),
    (
        "ms-settings:sound",
        "声音设置",
        "Sound settings 音量 调音量 调声音 调大音量 调小音量 麦克风 麦克风设置 调麦克风 调麦克风音量 话筒 话筒音量 扬声器 音频 声卡 耳机 切换耳机 没声音 切换声音输出 麦克风没声音 默认播放设备 默认麦克风 麦克风音量 音箱 speaker microphone headphones",
    ),
    (
        "ms-settings:notifications",
        "通知设置",
        "Notification settings 通知中心 系统通知 消息通知 通知和操作 消息提醒 关通知 关闭通知 关闭弹窗 弹窗通知 通知声音 免打扰 勿扰模式 do not disturb",
    ),
    (
        "ms-settings:powersleep",
        "电源和睡眠",
        "Power & sleep 电池 电源设置 睡眠设置 休眠 自动休眠 自动睡眠 睡眠时间 不休眠 不睡眠 关闭自动睡眠 屏幕超时 自动息屏 熄屏时间 电源模式 节电模式 省电模式 电量 电池使用情况 高性能 battery",
    ),
    (
        "ms-settings:storagesense",
        "存储设置",
        "Storage settings 存储空间 磁盘空间 硬盘空间 查看磁盘 存储占用 空间占用 空间不足 C盘满了 临时文件 清理临时文件 清理空间 查看清理建议 查看磁盘和卷 disk space temporary files",
    ),
    (
        "ms-settings:savelocations",
        "新内容的保存位置",
        "Where new content is saved 默认保存位置 修改保存位置 存储位置 保存位置 安装位置 应用安装位置 更改默认保存位置 save locations",
    ),
    (
        "ms-settings:multitasking",
        "多任务处理",
        "Multitasking 窗口贴靠 贴靠窗口 对齐窗口 窗口布局 分屏设置 虚拟桌面 多桌面 alt+tab 任务视图 snap layouts",
    ),
    (
        "ms-settings:project",
        "投影到此电脑",
        "Projecting to this PC 无线投影 无线显示器 手机投屏 投屏 接收投屏 投影到这台电脑 miracast",
    ),
    (
        "ms-settings:remotedesktop",
        "远程桌面连接设置",
        "Remote Desktop settings 远程桌面设置 开启远程桌面 启用远程桌面 关闭远程桌面 允许远程连接 远程访问设置",
    ),
    (
        "ms-settings:about",
        "关于本机",
        "About this PC 关于电脑 本机信息 关于系统 电脑配置 查看电脑配置 本机配置 系统版本 版本号 系统类型 设备规格 Windows规格 处理器 内存 查看内存 重命名这台电脑 修改电脑名称 改电脑名 设备信息 pc specs",
    ),
    // 设备
    (
        "ms-settings:bluetooth",
        "蓝牙和设备",
        "Bluetooth & devices 蓝牙 蓝牙设置 连蓝牙 连接蓝牙 打开蓝牙 关闭蓝牙 添加蓝牙 蓝牙配对 配对蓝牙 连接蓝牙耳机 连蓝牙耳机 蓝牙耳机 蓝牙鼠标 蓝牙键盘 蓝牙连接 lanya",
    ),
    (
        "ms-settings:connecteddevices",
        "已连接的设备",
        "Connected devices 设备列表 添加设备 移除设备 连接设备 其他设备 设备和打印机",
    ),
    (
        "ms-settings:printers",
        "打印机和扫描仪",
        "Printers & scanners 打印设置 添加打印机 默认打印机 连接打印机 扫描仪 打印队列 打印机设置",
    ),
    (
        "ms-settings:mousetouchpad",
        "鼠标设置",
        "Mouse settings 指针 鼠标速度 调鼠标速度 鼠标灵敏度 鼠标滚轮 滚动方向 鼠标左右键 主鼠标按钮 触摸板 触控板 touchpad",
    ),
    (
        "ms-settings:autoplay",
        "自动播放设置",
        "AutoPlay 插入U盘 U盘自动播放 可移动驱动器 自动打开U盘 内存卡",
    ),
    (
        "ms-settings:usb",
        "USB 设置",
        "USB settings USB设置 USB通知 USB连接 USB设备 U盘连接 连接问题提醒",
    ),
    // 网络
    (
        super::NETWORK_ID,
        "网络和 Internet",
        "Network & internet 网络 网络设置 网络状态 网络连接 网速 网卡设置 网络适配器设置 更改高级网络设置 网络重置设置 断网 无法上网 上不了网 网络属性 网络和互联网 查看网络状态 查看网速 以太网设置 有线网络设置 无线网络设置 设置wifi 设置Wi-Fi 设置WLAN 连接wifi网络 无线网卡设置 设置移动热点 配置飞行模式 忘记网络设置 DNS设置 修改DNS服务器 IP配置 network status",
    ),
    (
        "ms-settings:network-dialup",
        "拨号连接",
        "Dial-up 拨号上网 宽带拨号 宽带连接 新建连接 pppoe",
    ),
    (
        "ms-settings:network-proxy",
        "代理设置",
        "Proxy settings 代理 网络代理 系统代理 代理服务器 设置代理 开代理 关代理 关闭代理 自动检测设置 使用设置脚本 http代理 pac",
    ),
    (
        "ms-settings:network-vpn",
        "VPN 设置",
        "VPN settings vpn 添加vpn 连接vpn 虚拟专用网络 vpn连接 vpn设置",
    ),
    // 个性化
    (
        "ms-settings:personalization",
        "个性化设置",
        "Personalization 个性化 桌面个性化 外观设置 系统外观 自定义桌面 美化桌面",
    ),
    (
        "ms-settings:personalization-background",
        "桌面背景",
        "Desktop background 壁纸 桌面壁纸 背景 背景图片 改壁纸 换壁纸 更换壁纸 换桌面壁纸 改桌面壁纸 换个壁纸 改背景 换背景 设置壁纸 桌面图片 幻灯片放映 wallpaper bizhi",
    ),
    (
        "ms-settings:personalization-colors",
        "系统颜色",
        "Colors 颜色设置 主题色 强调色 窗口透明效果 深色模式 暗色模式 黑暗模式 黑色模式 浅色模式 亮色模式 切换深色模式 深色主题 dark mode light mode",
    ),
    (
        "ms-settings:themes",
        "系统主题",
        "Themes 主题 主题设置 桌面主题 换主题 改主题 桌面图标设置 更改桌面图标 显示桌面图标",
    ),
    (
        "ms-settings:lockscreen",
        "系统锁屏界面",
        "Lock screen 锁屏设置 锁屏壁纸 锁屏背景 换锁屏壁纸 锁屏图片 屏幕保护程序 屏保 设置屏保 屏幕保护 screensaver",
    ),
    (
        "ms-settings:personalization-start",
        "开始菜单设置",
        "Start menu 开始菜单 开始屏幕 推荐的项目 最近打开的项目 常用应用 开始布局",
    ),
    (
        "ms-settings:personalization-start-places",
        "开始菜单文件夹",
        "Start folders 开始菜单快捷方式 选择开始菜单文件夹 电源按钮旁的文件夹 显示哪些文件夹",
    ),
    (
        "ms-settings:taskbar",
        "任务栏设置",
        "Taskbar settings 任务栏 隐藏任务栏 自动隐藏任务栏 任务栏位置 任务栏对齐 任务栏图标 托盘图标 系统托盘 小组件 任务栏搜索",
    ),
    // 应用和用户
    (
        "ms-settings:appsfeatures",
        "已安装的应用",
        "Installed apps 卸载应用 应用和功能 卸载程序 卸载软件 删除软件 删除应用 软件卸载 卸载一个软件 已安装软件 应用列表 程序列表 卸载应用程序 重置应用 修复应用 后台应用权限 uninstall apps features",
    ),
    (
        "ms-settings:defaultapps",
        "默认应用",
        "Default apps 默认程序 默认浏览器 改默认浏览器 设置默认浏览器 默认打开方式 打开方式 文件关联 修改文件关联 按文件类型指定默认应用 默认播放器 default browser file associations",
    ),
    (
        "ms-settings:optionalfeatures",
        "可选功能",
        "Optional features 添加可选功能 添加功能 安装功能 管理可选功能 语言功能 无线显示器安装",
    ),
    (
        "ms-settings:appsforwebsites",
        "网站关联应用",
        "Apps for websites 网站应用 用应用打开网站 网站链接关联 通过应用打开链接",
    ),
    (
        "ms-settings:videoplayback",
        "视频播放设置",
        "Video playback 播放视频 视频增强 自动处理视频 流式视频 视频省电",
    ),
    (
        "ms-settings:yourinfo",
        "你的账户信息",
        "Your info 用户账户 用户帐户 账户设置 帐户设置 用户信息 个人资料 头像 换头像 账户头像 本地账户 微软账户 Microsoft账户 account picture",
    ),
    (
        "ms-settings:emailandaccounts",
        "电子邮件和账户",
        "Email & accounts 电子邮件和帐户 邮箱账户 添加邮箱 添加账户 应用使用的账户 邮件账号",
    ),
    (
        "ms-settings:signinoptions",
        "登录选项",
        "Sign-in options 登录设置 密码 登录密码 开机密码 改密码 修改密码 更改密码 设置密码 修改开机密码 pin 修改pin 更改pin 重置pin pin码 指纹登录 人脸识别 动态锁 windows hello password fingerprint",
    ),
    (
        "ms-settings:otherusers",
        "其他用户",
        "Other users 家庭和其他用户 添加用户 添加本地用户 新建账户 创建账户 添加账号 删除用户 管理用户 更改账户类型",
    ),
    (
        "ms-settings:workplace",
        "访问工作或学校账户",
        "Access work or school 工作或学校帐户 工作账户 学校账户 连接组织 加入域 工作和学校账户",
    ),
    (
        "ms-settings:sync",
        "同步设置",
        "Sync your settings 账户同步 设置同步 同步偏好设置 记住我的偏好 记住我的应用 Windows备份",
    ),
    // 隐私和应用权限
    (
        "ms-settings:privacy",
        "隐私设置",
        "Privacy settings 隐私和安全性 应用权限 权限管理 隐私权限 广告ID 广告标识符 隐私选项 应用访问权限",
    ),
    (
        "ms-settings:privacy-webcam",
        "摄像头权限",
        "Camera privacy 摄像头设置 相机权限 摄像机权限 摄像头访问权限 允许摄像头 打开摄像头 禁用摄像头 允许使用相机 摄像头用不了 webcam camera access",
    ),
    (
        "ms-settings:privacy-microphone",
        "应用麦克风权限",
        "Microphone privacy 麦克风权限 麦克风访问权限 录音权限 话筒权限 允许麦克风 允许录音 打开麦克风 无法使用麦克风 麦克风用不了 microphone access",
    ),
    (
        "ms-settings:privacy-location",
        "定位权限",
        "Location privacy 位置权限 定位 位置服务 定位服务 打开定位 关闭定位 允许访问位置 地理位置 gps",
    ),
    (
        "ms-settings:privacy-notifications",
        "通知访问权限",
        "Notification access 通知权限 允许读取通知 读取通知 应用访问通知",
    ),
    (
        "ms-settings:privacy-accountinfo",
        "账户信息权限",
        "Account info privacy 帐户信息权限 访问账户信息 个人信息权限",
    ),
    (
        "ms-settings:privacy-contacts",
        "联系人权限",
        "Contacts privacy 通讯录权限 访问联系人 允许访问通讯录",
    ),
    (
        "ms-settings:privacy-calendar",
        "日历权限",
        "Calendar privacy 日程权限 允许访问日历 访问日历",
    ),
    (
        "ms-settings:privacy-email",
        "电子邮件权限",
        "Email privacy 邮箱权限 邮件权限 访问邮件",
    ),
    (
        "ms-settings:privacy-tasks",
        "任务权限",
        "Tasks privacy 访问任务 任务列表权限",
    ),
    (
        "ms-settings:privacy-appdiagnostics",
        "应用诊断权限",
        "App diagnostics privacy 应用诊断 访问诊断信息 诊断其他应用",
    ),
    (
        "ms-settings:privacy-feedback",
        "诊断和反馈",
        "Diagnostics & feedback 反馈和诊断 诊断数据 反馈频率 可选诊断数据 发送诊断数据",
    ),
    // 辅助功能
    (
        "ms-settings:easeofaccess-mousepointer",
        "鼠标指针和触摸",
        "Mouse pointer & touch 鼠标指针 指针大小 指针颜色 鼠标颜色 光标大小 放大鼠标 触摸指示器",
    ),
    (
        "ms-settings:easeofaccess-keyboard",
        "键盘辅助功能",
        "Accessibility keyboard 粘滞键 黏滞键 关闭粘滞键 筛选键 切换键 屏幕键盘设置 虚拟键盘设置 打印屏幕 sticky keys filter keys",
    ),
    (
        "ms-settings:easeofaccess-mouse",
        "鼠标键设置",
        "Mouse keys 鼠标键 数字键盘控制鼠标 键盘移动鼠标",
    ),
    (
        "ms-settings:easeofaccess-colorfilter",
        "颜色筛选器",
        "Color filters 色彩滤镜 色盲模式 色弱模式 灰度 灰阶 黑白屏 颜色过滤器",
    ),
    (
        "ms-settings:easeofaccess-highcontrast",
        "对比度主题",
        "Contrast themes 高对比度 高对比度模式 对比度设置 高对比主题 high contrast",
    ),
    (
        "ms-settings:easeofaccess-magnifier",
        "系统放大镜设置",
        "Magnifier settings 屏幕放大 缩放级别 放大镜快捷键 关闭放大镜",
    ),
    (
        "ms-settings:easeofaccess-narrator",
        "系统讲述人设置",
        "Narrator settings 屏幕阅读器设置 关闭讲述人 讲述人语音 朗读屏幕",
    ),
    (
        "ms-settings:easeofaccess-audio",
        "音频辅助功能",
        "Accessibility audio 单声道 单声道音频 听力辅助 声音提醒 音频通知 mono audio",
    ),
    (
        "ms-settings:easeofaccess-closedcaptioning",
        "字幕设置",
        "Closed captions 隐藏式字幕 字幕样式 字幕大小 实时字幕设置",
    ),
    // 游戏和搜索
    (
        "ms-settings:gaming-gamebar",
        "游戏栏设置",
        "Game Bar 游戏栏 xbox游戏栏 游戏工具栏 xbox game bar win+g",
    ),
    (
        "ms-settings:gaming-gamedvr",
        "游戏捕获",
        "Game captures 游戏录制 屏幕录制 录屏设置 后台录制 游戏截图 游戏剪辑 game dvr",
    ),
    (
        "ms-settings:gaming-gamemode",
        "游戏模式",
        "Game Mode 打开游戏模式 关闭游戏模式 游戏优化 游戏性能",
    ),
    // 更新和安全
    (
        "ms-settings:windowsupdate",
        "Windows 更新",
        "Windows Update 系统更新 检查更新 检查系统更新 windows更新 暂停更新 恢复更新 更新系统 升级系统 系统升级 检查更新程序",
    ),
    (
        "ms-settings:windowsupdate-history",
        "更新历史记录",
        "Update history 查看更新历史记录 历史更新 补丁记录 更新记录 卸载更新 已安装的更新",
    ),
    (
        "ms-settings:windowsupdate-options",
        "更新高级选项",
        "Advanced update options 高级更新选项 更新选项 更新通知 自动更新 更新策略",
    ),
    (
        "ms-settings:windowsupdate-activehours",
        "更新使用时段",
        "Active hours 更改使用时段 活动时间 设置活动时间 防止自动重启 更新重启时间",
    ),
    (
        "ms-settings:delivery-optimization",
        "传递优化",
        "Delivery Optimization 传输优化 更新下载速度 从其他电脑下载 允许从其他电脑下载",
    ),
    (
        "ms-settings:activation",
        "系统激活",
        "Windows activation 激活 激活状态 Windows激活 激活Windows 激活系统 产品密钥 更改产品密钥 序列号 product key",
    ),
    (
        "ms-settings:recovery",
        "系统恢复",
        "Recovery 恢复 恢复选项 重置此电脑 重置电脑 重装系统 恢复出厂设置 高级启动 回退系统 回退版本 reset this pc",
    ),
    (
        "ms-settings:troubleshoot",
        "疑难解答",
        "Troubleshoot 疑难解答设置 故障排除 其他疑难解答 问题排查 疑难解答程序",
    ),
    (
        "ms-settings:windowsdefender",
        "Windows 安全中心",
        "Windows Security 安全中心 病毒和威胁防护 防病毒 防火墙和网络保护 杀毒软件 defender",
    ),
    (
        "ms-settings:findmydevice",
        "查找我的设备",
        "Find my device 查找设备 设备定位 查找电脑 丢失设备 找回电脑",
    ),
];

pub(super) const WIN10_1809: &[Page] = &[
    (
        "ms-settings:regionformatting",
        "区域格式",
        "Regional format 日期格式 时间格式 修改日期格式 改时间格式 24小时制 12小时制 二十四小时制 短日期 长日期 一周的第一天",
    ),
    (
        "ms-settings:display-advanced",
        "高级显示设置",
        "Advanced display 刷新率 屏幕刷新率 改刷新率 调刷新率 高刷 赫兹 显示器信息 显示适配器 refresh rate hz",
    ),
    (
        "ms-settings:apps-volume",
        "音量合成器",
        "Volume mixer 混音器 混音器设置 音量混合器 应用音量 单独调音量 软件音量 应用音量和设备首选项 分应用音量 单个应用音量",
    ),
    (
        "ms-settings:sound-devices",
        "管理声音设备",
        "Sound devices 音频设备 录音设备 播放设备 输出设备 输入设备 声音设备 禁用麦克风 启用扬声器 所有声音设备",
    ),
    (
        "ms-settings:storagepolicies",
        "存储感知",
        "Storage Sense 自动释放空间 自动清理 自动清理垃圾 自动清理临时文件 回收站自动清理 清理周期",
    ),
    (
        "ms-settings:clipboard",
        "系统剪贴板",
        "Windows clipboard 剪贴板设置 剪贴板历史 剪贴板历史记录 剪切板 云剪贴板 跨设备同步剪贴板 剪贴板同步 win+v",
    ),
    (
        "ms-settings:fonts",
        "字体设置",
        "Fonts 字体 安装字体 添加字体 字体管理 查看字体 系统字体 字体预览",
    ),
    (
        "ms-settings:startupapps",
        "启动应用",
        "Startup apps 开机自启 开机启动 开机启动项 开机自动启动 自启动 开机自启动 关闭开机启动 禁用启动项 自启软件 启动项 管理启动项 关闭自启 禁用开机自启 自动启动 开机运行 startup",
    ),
    (
        "ms-settings:privacy-documents",
        "文档权限",
        "Documents privacy 访问文档 文档库权限 文档文件夹权限",
    ),
    (
        "ms-settings:privacy-pictures",
        "图片权限",
        "Pictures privacy 图库权限 照片权限 访问图片 图片库权限",
    ),
    (
        "ms-settings:privacy-videos",
        "视频权限",
        "Videos privacy 视频库权限 访问视频 视频文件夹权限",
    ),
    (
        "ms-settings:privacy-broadfilesystemaccess",
        "文件系统权限",
        "File system privacy 文件访问权限 访问文件系统 应用访问文件",
    ),
    (
        "ms-settings:privacy-speech",
        "在线语音识别",
        "Online speech recognition 语音识别权限 在线语音 云语音识别",
    ),
    (
        "ms-settings:privacy-speechtyping",
        "墨迹书写和键入个性化",
        "Inking & typing personalization 个人词典 清除个人词典 手写识别 自定义词典 键入个性化",
    ),
    (
        "ms-settings:easeofaccess-display",
        "文字大小",
        "Text size 文本大小 字体大小 调大字体 放大字体 改字体大小 文字放大 字号 调字号 放大文字 屏幕文字",
    ),
    (
        "ms-settings:delivery-optimization-advanced",
        "传递优化高级选项",
        "Advanced Delivery Optimization options 下载限速 更新限速 上传限制 下载带宽限制 限制更新带宽",
    ),
];

pub(super) const WIN10_2004: &[Page] = &[
    (
        "ms-settings:easeofaccess-cursor",
        "文本光标",
        "Text cursor 文本光标指示器 光标粗细 文本光标颜色 打字光标",
    ),
    (
        "ms-settings:privacy-downloadsfolder",
        "下载文件夹权限",
        "Downloads folder privacy 下载权限 访问下载文件夹 下载目录权限",
    ),
    (
        "ms-settings:privacy-voiceactivation",
        "语音激活权限",
        "Voice activation 语音唤醒 语音激活 唤醒词",
    ),
    (
        "ms-settings:windowsupdate-optionalupdates",
        "可选更新",
        "Optional updates 驱动更新 更新驱动 驱动程序更新 可选驱动 查看可选更新",
    ),
    (
        "ms-settings:search-permissions",
        "搜索权限",
        "Search permissions 安全搜索 云内容搜索 搜索历史记录 清除搜索历史 搜索权限设置 safe search",
    ),
];

pub(super) const WIN11: &[Page] = &[
    (
        "ms-settings:camera",
        "摄像头设置",
        "Camera settings 相机设置 摄像头管理 管理摄像头 网络摄像头 调摄像头 摄像头亮度 cameras",
    ),
    (
        "ms-settings:network-advancedsettings",
        "高级网络设置",
        "Advanced network settings 网卡 网络适配器 网卡设置 禁用网卡 更改适配器选项 网络重置 重置网络 网络连接设置 network adapters network reset",
    ),
    (
        "ms-settings:personalization-textinput",
        "文本输入外观",
        "Text input personalization 触摸键盘主题 输入法主题 输入法外观 键盘主题 键盘皮肤 表情面板",
    ),
    (
        "ms-settings:easeofaccess-visualeffects",
        "视觉效果",
        "Visual effects 动画效果 系统动画 关闭动画 透明效果 始终显示滚动条 animation effects",
    ),
    (
        "ms-settings:storagerecommendations",
        "清理建议",
        "Cleanup recommendations 清理大文件 清理未使用的应用 删除临时文件 释放磁盘空间 清理系统垃圾",
    ),
    (
        "ms-settings:disksandvolumes",
        "磁盘和卷",
        "Disks & volumes 磁盘与卷 磁盘分区 硬盘分区 分区管理 磁盘属性 存储设备",
    ),
    (
        "ms-settings:privacy-musiclibrary",
        "音乐库权限",
        "Music library privacy 音乐权限 访问音乐库 访问音乐文件",
    ),
];

pub(super) const ETHERNET: &[Page] = &[(
    "ms-settings:network-ethernet",
    "以太网",
    "Ethernet 有线网络 有线网 网线 宽带连接设置 局域网 网络配置 网络属性设置 IP设置 更改IP 修改IP 固定IP 静态IP 自动获取IP dns 修改dns 设置dns dns服务器 dhcp",
)];

pub(super) const WIFI: &[Page] = &[
    (
        "ms-settings:network-wifi",
        "无线网络",
        "Wi-Fi wifi 无线网 WLAN 连接Wi-Fi wifi设置 无线网络设置 连wifi 连接wifi 连接无线网 无线网卡 无线连接 搜索wifi 打开wifi 无线局域网 无线网络DNS wifi密码 无线网络密码",
    ),
    (
        "ms-settings:network-wifisettings",
        "管理已知网络",
        "Manage known networks 已保存的网络 忘记网络 忘记wifi 删除wifi 管理wifi 忘记无线网络 已连接的wifi",
    ),
    (
        "ms-settings:network-mobilehotspot",
        "移动热点",
        "Mobile hotspot 热点 个人热点 无线热点 手机热点 开热点 开启热点 分享网络 网络共享 电脑开热点 共享wifi",
    ),
    (
        "ms-settings:network-airplanemode",
        "飞行模式",
        "Airplane mode 关闭飞行模式 开启飞行模式 飞行模式设置 航空模式",
    ),
];

pub(super) const PINYIN: &[Page] = &[
    (
        "ms-settings:regionlanguage-chsime-pinyin",
        "微软拼音",
        "Microsoft Pinyin 微软拼音输入法 拼音输入法 微软拼音设置 输入法 拼音设置 候选词 候选字 候选词设置 调整候选词数量 候选窗口 拼音候选词 模糊拼音 全拼 双拼 简繁切换 拼音词库 weiruanpinyin wrpy",
    ),
    (
        "ms-settings:regionlanguage-chsime-pinyin-keyconfig",
        "拼音输入法按键设置",
        "Microsoft Pinyin key settings 中英文切换 切换中英文 中英文切换快捷键 拼音快捷键 按键设置 中文英文切换 shift切换",
    ),
];

pub(super) const WUBI: &[Page] = &[(
    "ms-settings:regionlanguage-chsime-wubi",
    "微软五笔",
    "Microsoft Wubi 五笔 微软五笔输入法 五笔输入法 微软五笔设置 五笔设置 五笔词库 五笔候选词 输入法 weiruanwubi wrwb",
)];
