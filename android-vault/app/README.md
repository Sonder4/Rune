# Rune Vault 0.2.0 · Android 预览版

适用于 Android 10 及以上的 ARM64 和 x86_64 设备。应用 ID 为 `art.rune.vault`。与 RuneCard分开安装，独立签名、独立数据目录，不申请网络、无障碍或悬浮窗权限。

**预览版未经独立安全审计。请用测试账户评估，保留原验证器和账户恢复码。** 密码和验证码放在同一库时，一次解锁可以访问两者。请勿把唯一的第二因素或恢复材料只放在这个库里。

## 个人保险库

- 首次启动设置至少 12 个字符的主密码，也可以用原主密码恢复自己可信的 KDBX 4.x 备份。主密码不能找回。本机只有一个库，恢复仅在空库初始化前开放，避免覆盖已有数据。
- 添加名称、分组、账号、密码、网址和备注。支持搜索、收藏、编辑、删除及密码生成。保存时在后台用 Kotpass 重新编码并解码核对，再用 AtomicFile 写入。
- 验证码支持标准 TOTP 二维码、图片和手动 Base32 密钥。暂不处理 HOTP、Google 批量迁移码和推送验证。手机时间需准确。验证码随时间变化，轻触复制。
- 切入后台立即锁定，闲置两分钟锁定。从图片选择器返回需要再次解锁。复制内容标记为敏感，15 秒后仅在系统仍允许且剪贴板仍属于本次复制时尝试清除。
- 设置中可启用系统强生物识别。Keystore 密钥仅负责在设备上包装主密码，更换设备或生物识别失效时仍需主密码。更改主密码后请重新启用生物识别并重新导出备份。
- 导出使用系统文件选择器，导出后重新读取并核对密文。应用不自行同步，用户选择的外部文件提供程序可能同步文件。更换设备前请在另一台设备上验证恢复。卸载会丢失本地库。
- 仅验证了基本登录字段和 otp 属性。不要用它改写包含附件、回收站、高级属性等内容的唯一副本。暂不支持系统自动填充。

## 构建

安装 JDK 21、Gradle 8.14.3、Android SDK Platform 36、Build Tools 35.0.0、NDK 28.2.13676358 和 Rust stable，配置 JAVA_HOME 和 ANDROID_HOME。

```sh
rustup target add aarch64-linux-android x86_64-linux-android
bash build.sh
```

生成 RuneVault.apk。签名材料保存于本机 ~/.local/share/rune-vault，请妥善备份，不要提交。Debug 使用独立包名后缀 .qa，供合成数据测试，允许截屏。仅使用 release 包做正式设备评估。

KDBX 由 Kotpass 0.13.0 读写，Okio 3.15.0 处理流。totp-rs 6.0.0 通过 JNI 生成验证码，native/build.sh 运行 RFC 6238 附录 B 测试。ZXing Core 3.5.3 在设备上处理二维码。许可文件见 src/main/assets/licenses。

应用与 RuneCard共用仓库根目录的 android-common/res。Gradle 从 assets/rune-source.png 复制桌面版图标。升级请使用原签名覆盖安装，保留已有加密库。升级前建议先导出备份。
