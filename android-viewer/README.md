# RuneCard 1.4.0 · Android

Android 8 及以上，支持 ARM64 和 x86_64。安装 RuneCard.apk 后，在文件管理器点击 .runecard 或在应用内选择「打开 Card」。无需联网或全盘访问。仅展示，不校验或兑换密钥。仅在当前会话保留卡面。

## 使用

- 支持 [Card 内嵌音频](../docs/card-audio.md)。点播放或暂停，使用左右箭头切换音轨。切到后台时暂停。

- 轻触卡面翻面，拖动旋转，松手后自动回正。闲置后画面停稳，触摸恢复流光。
- 点「飞出到桌面」，首次在系统设置找到 RuneCard，打开显示在其他应用上层，返回 App。按 Home 即可在桌面查看。
- 悬浮窗固定居中，拖卡面旋转，双指缩放。点 × 或「收回」结束前台服务。部分厂商可能限制后台运行或在敏感页面隐藏悬浮窗。
- 系统关联使用 ACTION_VIEW，兼容 application/x-runecard、application/octet-stream 和 URI 中带 .runecard 后缀的文件。某些文件管理器隐藏后缀或阻止未知文件启动，可改用应用内选择。通用二进制类型可能让本应用出现在其他文件的候选列表，建议选「仅此一次」。

## 实现与验证

native/build.rs 从 ../../src/card.rs 提取桌面场景、纹理和渲染实现，native/src/lib.rs 直接引用桌面 cardview.rs。JNI 在单独线程处理场景和帧，安卓主界面和透明悬浮窗共用该场景。特效取决于Card的场景及贴图，示例仅含正反面。优先使用 OpenGL ES 3 透明 TextureView 按屏幕像素绘制，着色器基于 holo-card-3d，许可见 assets/holo-LICENSE。GPU 不可用时回退到动态分辨率的 Rust CPU 渲染器。悬浮窗口使用安卓原生手势及独立过渡动画。

读取 RUNECARD v1，文件头限 1 MiB，图层区限 64 MiB，单层压缩数据限 16 MiB，单边至多 4096，宽高比在 1:2 至 2:1 之间，闪点至多 512。仅场景参数、光效增益和图片传入原生库。

Linux 构建需 JDK 21、Android SDK Platform 36、Build Tools 35.0.0、NDK 28.2.13676358、Rust 及 zip。设置 JAVA_HOME、ANDROID_HOME，运行以下命令。签名材料在 ~/.local/share/rune-viewer，更新请保留。美术资源已包含。
```sh
rustup target add aarch64-linux-android x86_64-linux-android
bash build.sh
```
使用有占位密钥的测试卡在主机对比桌面与移动 CPU 渲染路径的 RGBA 输出。
```sh
cd native
RUNE_TEST_CARD=/path/to/fixture.runecard cargo test --release compare_desktop_pixels -- --ignored --nocapture
```

新版与 Rune 保险库共用仓库根目录的 android-common/res。构建脚本直接读取 assets/rune-source.png，不再从示例 Card 生成图标。新版可覆盖安装同签名的旧版本。打开 Card 在右上角，翻面和飞出到桌面在下方。
