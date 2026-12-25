package art.rune.vault

import android.app.Activity
import android.content.*
import android.content.pm.PackageManager
import android.graphics.*
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.*
import android.text.*
import android.text.method.PasswordTransformationMethod
import android.view.*
import android.view.inputmethod.*
import android.widget.*
import app.keemobile.kotpass.database.modifiers.modifyCredentials
import app.keemobile.kotpass.models.*
import java.time.LocalDate
import java.util.UUID
import java.util.concurrent.Executors

class Vault : Activity() {
    private val store by lazy { Store(noBackupFilesDir) }
    private val bio by lazy { Bio(this) }
    private var book: Book? = null
    private var epoch = 0
    private var stopped = false
    private var busy = false
    private var tab = 0
    private var fav = false
    private var folder = ""
    private var query = ""
    private var pendingImage: Uri? = null
    private var restore: Uri? = null
    private val main = Handler(Looper.getMainLooper())
    private var back: () -> Unit = { finish() }
    private var refresh: (() -> Unit)? = null
    private val idle = Runnable { if (book != null) lock() }
    private val pulse =
        object : Runnable {
            override fun run() {
                if (!stopped) refresh?.invoke()
                main.postDelayed(this, 1020 - System.currentTimeMillis() % 1000)
            }
        }

    companion object {
        val queue = Executors.newSingleThreadExecutor()
        const val PICK = 41
        const val EXPORT = 42
        const val IMPORT = 43
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (!BuildConfig.DEBUG) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (Build.VERSION.SDK_INT >= 31) window.setHideOverlayWindows(true)
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        lock()
        main.post(pulse)
    }

    override fun onStart() {
        super.onStart()
        stopped = false
    }

    // A rapid Home / resume transition may cancel onStop before it runs.
    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        lock()
    }

    override fun onStop() {
        stopped = true
        lock()
        super.onStop()
    }

    override fun onDestroy() {
        epoch++
        bio.cancel()
        main.removeCallbacksAndMessages(null)
        super.onDestroy()
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        arm()
    }

    private fun arm() {
        main.removeCallbacks(idle)
        if (book != null) main.postDelayed(idle, 120000)
    }

    @Deprecated("System back")
    override fun onBackPressed() {
        if (!busy) back()
    }

    private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()

    private fun lock() {
        epoch++
        bio.cancel()
        book = null
        refresh = null
        query = ""
        fav = false
        folder = ""
        tab = 0
        pendingImage = null
        restore = null
        main.removeCallbacks(idle)
        gate()
    }

    private fun <T> work(message: String, fail: String, job: () -> T, done: (T) -> Unit) {
        if (busy) return
        busy = true
        val id = epoch
        shade.visibility = View.VISIBLE
        status.text = message
        queue.execute {
            val result = runCatching { job() }
            runOnUiThread {
                if (isDestroyed) return@runOnUiThread
                busy = false
                if (id != epoch || stopped) {
                    gate()
                    return@runOnUiThread
                }
                shade.visibility = View.GONE
                result.fold({ done(it) }, { toast(fail) })
            }
        }
    }

    private fun enter(db: Book) {
        book = db
        restore = null
        arm()
        home()
        val u = pendingImage ?: return
        pendingImage = null
        work("正在识别二维码", "图片里没有可用的二维码", { photo(this, u) }) { scanned(it) }
    }

    private fun copy(text: String) {
        if (text.isBlank()) return
        val clip = ClipData.newPlainText("Rune", text)
        val marker = UUID.randomUUID().toString()
        clip.description.extras =
            PersistableBundle().apply {
                putBoolean("android.content.extra.IS_SENSITIVE", true)
                putString("runeID", marker)
            }
        val clipboard = getSystemService(android.content.ClipboardManager::class.java)
        clipboard.setPrimaryClip(clip)
        Handler(Looper.getMainLooper())
            .postDelayed(
                {
                    runCatching {
                        if (clipboard.primaryClipDescription?.extras?.getString("runeID") == marker)
                            clipboard.clearPrimaryClip()
                    }
                },
                15000,
            )
        if (Build.VERSION.SDK_INT < 33) toast("已复制")
    }

    private fun unlock(pw: String) {
        if (pw.isEmpty()) {
            toast("请输入主密码")
            return
        }
        work("正在解锁", "主密码错误或文件无法读取", { store.read(store.bytes(), creds(pw)) }, ::enter)
    }

    private lateinit var shell: LinearLayout
    private lateinit var body: LinearLayout
    private lateinit var shade: LinearLayout
    private lateinit var status: TextView

    private fun dp(i: Int) = (i * resources.displayMetrics.density + .5f).toInt()

    private fun bg(color: Int, r: Int = 6, stroke: Int = 0) =
        GradientDrawable().apply {
            setColor(color)
            cornerRadius = dp(r).toFloat()
            if (stroke != 0) setStroke(dp(1), stroke)
        }

    private fun box(horizontal: Boolean = false) =
        LinearLayout(this).apply {
            orientation = if (horizontal) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
            gravity = if (horizontal) Gravity.CENTER_VERTICAL else Gravity.CENTER_HORIZONTAL
        }

    private fun <T : View> LinearLayout.put(
        v: T,
        h: Int = -2,
        w: Int = -1,
        t: Int = 0,
        weight: Float = 0f,
        start: Int = 0,
    ): T {
        val p = LinearLayout.LayoutParams(if (w > 0) dp(w) else w, if (h > 0) dp(h) else h, weight)
        p.topMargin = dp(t)
        p.marginStart = dp(start)
        addView(v, p)
        return v
    }

    private fun txt(
        s: String,
        size: Int = 15,
        color: Int = ink,
        bold: Boolean = false,
        center: Boolean = false,
    ) =
        TextView(this).apply {
            text = s
            textSize = size.toFloat()
            setTextColor(color)
            typeface = Typeface.create("sans-serif", if (bold) Typeface.BOLD else Typeface.NORMAL)
            gravity = if (center) Gravity.CENTER else Gravity.CENTER_VERTICAL
            includeFontPadding = false
        }

    private fun action(s: String, primary: Boolean = false, color: Int = ink, click: () -> Unit) =
        txt(s, 15, if (primary) Color.WHITE else color, true, true).apply {
            setBackgroundResource(
                if (primary) R.drawable.rune_primary else R.drawable.rune_secondary
            )
            setOnClickListener { click() }
        }

    private fun icon(name: String, label: String, tint: Int = ink, click: () -> Unit): View =
        FrameLayout(this).apply {
            contentDescription = label
            addView(
                Glyph(this@Vault, name, tint),
                FrameLayout.LayoutParams(dp(22), dp(22), Gravity.CENTER),
            )
            setOnClickListener { click() }
        }

    private fun LinearLayout.hint(s: String, top: Int = 12) = put(txt(s, 13, muted), t = top)

    private fun LinearLayout.input(
        label: String,
        placeholder: String = "",
        pw: Boolean = false,
        initial: String = "",
    ): EditText {
        if (label.isNotBlank()) put(txt(label, 13, muted, true), t = 16)
        return put(
            EditText(this@Vault).apply {
                setSingleLine()
                setText(initial)
                hint = placeholder
                setTextColor(ink)
                setHintTextColor(0xff858585.toInt())
                textSize = 16f
                background =
                    android.graphics.drawable.StateListDrawable().apply {
                        addState(intArrayOf(android.R.attr.state_focused), bg(Color.WHITE, 6, ink))
                        addState(intArrayOf(), bg(Color.WHITE, 6, 0xffd0d0d0.toInt()))
                    }
                inputType =
                    InputType.TYPE_CLASS_TEXT or
                        (if (pw) InputType.TYPE_TEXT_VARIATION_PASSWORD
                        else InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS)
                imeOptions =
                    EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_ACTION_DONE
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
                isSaveEnabled = false
                setPadding(dp(15), 0, dp(15), 0)
                if (pw) transformationMethod = PasswordTransformationMethod.getInstance()
            },
            53,
            t = 8,
        )
    }

    private fun page(
        title: String,
        nav: Boolean = false,
        onBack: (() -> Unit)? = null,
    ): LinearLayout {
        refresh = null
        back = onBack ?: { if (book != null) lock() else finish() }
        currentFocus?.let {
            getSystemService(InputMethodManager::class.java)
                .hideSoftInputFromWindow(it.windowToken, 0)
        }
        val root = FrameLayout(this)
        root.setBackgroundColor(Color.WHITE)
        root.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        root.filterTouchesWhenObscured = true
        root.setOnApplyWindowInsetsListener { v, i ->
            v.setPadding(
                i.systemWindowInsetLeft,
                i.systemWindowInsetTop,
                i.systemWindowInsetRight,
                i.systemWindowInsetBottom,
            )
            i
        }
        shell = box()
        root.addView(shell, -1, -1)
        val bar = shell.put(box(true), 66)
        bar.setPadding(dp(22), 0, dp(22), 0)
        if (onBack != null) bar.put(icon("back", "返回") { back() }, 44, 36)
        else
            bar.put(
                ImageView(this).apply {
                    setImageResource(R.drawable.rune_dog)
                    outlineProvider =
                        object : ViewOutlineProvider() {
                            override fun getOutline(v: View, out: android.graphics.Outline) {
                                out.setRoundRect(0, 0, v.width, v.height, dp(7).toFloat())
                            }
                        }
                    clipToOutline = true
                },
                31,
                31,
            )
        bar.put(
            txt(title, 19, ink, true).apply {
                setSingleLine()
                ellipsize = TextUtils.TruncateAt.END
            },
            44,
            0,
            weight = 1f,
            start = 10,
        )
        if (nav) {
            bar.put(icon("lock", "立即锁定", ink) { lock() }, 44, 44)
            if (tab != 2)
                bar.put(
                    icon("plus", "添加账户", Color.WHITE) { if (tab == 1) addCode() else editor() }
                        .apply { background = bg(primaryInk, 6) },
                    40,
                    40,
                    start = 6,
                )
        } else if (onBack == null)
            bar.put(txt(if (BuildConfig.DEBUG) "测试版" else "本机加密", 12, muted, false, true), 29, 78)
        shell.put(View(this).apply { setBackgroundColor(lineColor) }, 1)
        val scroll =
            shell.put(
                ScrollView(this).apply {
                    isVerticalScrollBarEnabled = false
                    defaultFocusHighlightEnabled = false
                },
                0,
                weight = 1f,
            )
        body = box().apply { setPadding(dp(22), dp(6), dp(22), dp(26)) }
        scroll.addView(body, -1, -2)
        if (nav) {
            shell.put(View(this).apply { setBackgroundColor(lineColor) }, 1)
            val strip = shell.put(box(true), 70)
            listOf("保险库", "验证码", "设置").forEachIndexed { i, name ->
                val tint = if (tab == i) primaryInk else muted
                val item = strip.put(box(), 56, 0, weight = 1f)
                item.gravity = Gravity.CENTER
                item.put(Glyph(this, listOf("vault", "clock", "settings")[i], tint), 23, 23)
                item.put(txt(name, 12, tint, tab == i, true), 18, t = 5)
                item.put(
                    View(this).apply {
                        setBackgroundColor(if (tab == i) primaryInk else Color.TRANSPARENT)
                    },
                    2,
                    22,
                    t = 5,
                )
                item.setOnClickListener {
                    tab = i
                    fav = false
                    folder = ""
                    query = ""
                    home()
                }
            }
        }
        shade =
            box().apply {
                gravity = Gravity.CENTER
                setBackgroundColor(0xf5ffffff.toInt())
                isClickable = true
                visibility = View.GONE
            }
        shade.put(ProgressBar(this), 42, 42)
        status = shade.put(txt("正在处理", 15, ink, true, true), 36, t = 14)
        root.addView(shade, -1, -1)
        setContentView(root)
        return body
    }

    private fun gate() {
        val exists = store.exists()
        val file = restore
        val creating = !exists && file == null
        val col =
            page(
                "Rune 保险库",
                onBack =
                    if (file != null)
                        ({
                            restore = null
                            gate()
                        })
                    else null,
            )
        with(col) {
            put(
                Emblem(this@Vault, if (exists) "lock" else "vault"),
                if (creating) 141 else 165,
                t = 16,
            )
            put(
                txt(
                    if (creating) "创建你的保险库" else if (exists) "欢迎回来" else "恢复保险库",
                    24,
                    ink,
                    true,
                    true,
                ),
                44,
            )
            put(
                txt(
                    when {
                        creating -> "离线保存密码与动态验证码"
                        file != null -> "输入这份 KDBX 备份的主密码"
                        pendingImage != null -> "解锁后继续识别二维码"
                        else -> "解锁本机上的私人空间"
                    },
                    14,
                    muted,
                    center = true,
                ),
                30,
                t = 3,
            )
            val pass = input("主密码", if (creating) "至少 12 个字符" else "输入主密码", true)
            val confirm = if (creating) input("确认主密码", "再输入一次", true) else null
            if (creating) hint("主密码无法找回，请妥善保管并定期导出加密备份。")
            val go =
                put(
                    action(if (creating) "创建保险库" else if (exists) "解锁" else "验证并恢复", true) {
                        val p = pass.text.toString()
                        when {
                            creating && (p.trim().length < 12 || p != confirm?.text.toString()) ->
                                toast("至少 12 个字符，两次输入需一致")
                            creating -> work("正在创建保险库", "创建失败，请检查存储空间", { store.new(p) }, ::enter)
                            file != null ->
                                work(
                                    "正在验证备份",
                                    "口令不符或备份不受支持",
                                    {
                                        val raw =
                                            contentResolver.openInputStream(file)!!.use { input ->
                                                val out = java.io.ByteArrayOutputStream()
                                                val b = ByteArray(8192)
                                                while (true) {
                                                    val n = input.read(b)
                                                    if (n < 0) break
                                                    require(out.size() + n <= Store.MAX)
                                                    out.write(b, 0, n)
                                                }
                                                out.toByteArray()
                                            }
                                        store.restore(raw, p)
                                    },
                                    ::enter,
                                )
                            else -> unlock(p)
                        }
                    },
                    55,
                    t = 21,
                )
            (confirm ?: pass).setOnEditorActionListener { _, _, _ ->
                go.performClick()
                true
            }
            if (creating) put(action("从 KDBX 备份恢复", false, ink) { choose(IMPORT) }, 52, t = 11)
            if (exists && bio.available())
                put(
                    action("使用生物识别解锁", false, ink) {
                        bio.start(null, { toast("请改用主密码解锁") }) { it?.let(::unlock) }
                    },
                    52,
                    t = 11,
                )
        }
    }

    private fun home() {
        val db = book ?: return
        if (tab == 2) {
            settings()
            return
        }
        val otp = tab == 1
        val all =
            db.rows()
                .filter { !otp || it.entry.value("otp").isNotBlank() }
                .sortedByDescending { it.entry.favorite }
        val col = page(if (otp) "动态验证码" else "Rune 保险库", true)
        with(col) {
            if (all.isEmpty()) {
                put(Emblem(this@Vault, if (otp) "clock" else "vault"), 157, t = 42)
                put(txt(if (otp) "添加第一个验证码" else "把常用账户放在这里", 20, ink, true, true), 40, t = 4)
                put(
                    txt(
                        if (otp) "扫描二维码，或输入服务提供的密钥" else "添加登录信息，也可以单独保存验证码",
                        14,
                        muted,
                        center = true,
                    ),
                    36,
                )
                put(
                    action(if (otp) "添加验证码" else "＋  添加账户", true) {
                        if (otp) addCode() else editor()
                    },
                    54,
                    t = 25,
                )
                if (!otp) put(action("生成随机密码", false, ink) { generator(null) }, 52, t = 11)
                return
            }
            val heading = put(box(true), 40, t = 10)
            heading.put(txt(if (otp) "轻触数字复制" else "全部账户", 14, muted), -2, 0, weight = 1f)
            heading.put(txt("${all.size} 项", 13, muted), w = -2)
            val search = input("", "搜索名称、账号或分组", initial = query)
            val strip = box(true)
            put(
                HorizontalScrollView(this@Vault).apply {
                    isHorizontalScrollBarEnabled = false
                    addView(strip)
                },
                46,
                t = 10,
            )
            fun chip(s: String, selected: Boolean, onTap: () -> Unit) {
                strip.put(
                    txt(s, 13, if (selected) Color.WHITE else muted, true, true).apply {
                        setPadding(dp(15), 0, dp(15), 0)
                        background = bg(if (selected) primaryInk else panel, 6)
                        setOnClickListener {
                            onTap()
                            home()
                        }
                    },
                    36,
                    -2,
                    start = 4,
                )
            }
            chip("全部", !fav && folder == "") {
                fav = false
                folder = ""
            }
            chip("★ 收藏", fav) {
                fav = !fav
                folder = ""
            }
            all.map { it.folder.name }
                .distinct()
                .forEach { g ->
                    chip(g, g == folder) {
                        folder = g
                        fav = false
                    }
                }
            val list = put(box())
            fun show() {
                list.removeAllViews()
                val visible =
                    all.filter { r ->
                        (!fav || r.entry.favorite) &&
                            (folder == "" || folder == r.folder.name) &&
                            listOf(
                                    r.entry.title,
                                    r.entry.value("UserName"),
                                    r.entry.value("URL"),
                                    r.folder.name,
                                )
                                .any { it.contains(query, true) }
                    }
                val ticks = mutableListOf<() -> Unit>()
                if (visible.isEmpty()) list.put(txt("没有匹配的账户", 15, muted, center = true), 80)
                visible.forEach { item ->
                    val en = item.entry
                    list.put(View(this@Vault).apply { setBackgroundColor(lineColor) }, 1, t = 6)
                    val block = list.put(box())
                    block.setPadding(0, dp(13), 0, dp(10))
                    val row = block.put(box(true))
                    val tint = ink
                    row.put(
                        txt(en.title.take(1).uppercase(), 20, tint, true, true).apply {
                            background = bg(panel, 7, lineColor)
                        },
                        44,
                        44,
                    )
                    val info = row.put(box(), -2, 0, weight = 1f, start = 13)
                    fun brief(s: String, size: Int, color: Int) =
                        info.put(
                            txt(s, size, color, size == 16).apply {
                                setSingleLine()
                                ellipsize = TextUtils.TruncateAt.END
                            },
                            24,
                        )
                    brief(en.title, 16, ink)
                    brief(en.value("UserName").ifBlank { item.folder.name }, 13, muted)
                    row.put(
                        txt(
                                if (en.favorite) "★" else "☆",
                                22,
                                if (en.favorite) primaryInk else muted,
                                false,
                                true,
                            )
                            .apply {
                                setOnClickListener {
                                    val tags =
                                        if (en.favorite) en.tags - "RuneFavorite"
                                        else en.tags + "RuneFavorite"
                                    save(db.withEntry(item, en.copy(tags = tags), item.folder.name))
                                }
                            },
                        44,
                        42,
                    )
                    block.setOnClickListener { details(item) }
                    if (otp) ticks += codeRow(block, en.value("otp"))
                }
                refresh = { ticks.forEach { it() } }
            }
            show()
            search.addTextChangedListener(
                object : TextWatcher {
                    override fun afterTextChanged(e: Editable?) {
                        query = e.toString().trim()
                        show()
                    }

                    override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}

                    override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                }
            )
        }
    }

    private fun codeRow(parent: LinearLayout, u: String): () -> Unit {
        val line = parent.put(box(true), 53, t = 9)
        val token =
            line.put(
                txt("", 28, primaryInk, true).apply {
                    typeface = Typeface.MONOSPACE
                    letterSpacing = .04f
                },
                50,
                0,
                weight = 1f,
            )
        val ring = line.put(Glyph(this, "ring", ink), 24, 24)
        val rem = line.put(txt("", 13, muted, true, true), 36, 44)
        val step =
            runCatching { Uri.parse(u).getQueryParameter("period")?.toLong() ?: 30L }
                .getOrDefault(30L)
                .coerceIn(1, 86400)
        var interval = -1L
        val tick: () -> Unit = {
            val t = System.currentTimeMillis() / 1000
            if (interval != t / step) {
                interval = t / step
                val value = Codes.token(u, t)
                token.text =
                    value?.let { it.chunked((it.length + 1) / 2).joinToString(" ") } ?: "格式不支持"
            }
            val left = step - t % step
            rem.text = "${left}s"
            ring.part = left.toFloat() / step
            ring.tint = if (left <= 5) muted else ink
            ring.invalidate()
        }
        line.setOnClickListener { Codes.token(u, System.currentTimeMillis() / 1000)?.let(::copy) }
        tick()
        return tick
    }

    private fun details(item: Row) {
        val en = item.entry
        val col = page("账户详情", onBack = ::home)
        with(col) {
            put(txt(en.title, 26, ink, true), t = 10)
            hint(item.folder.name, 6)
            fun field(k: String, label: String) {
                val text = en.value(k)
                if (text.isEmpty()) return
                hint(label, 20)
                val row =
                    put(
                        box(true).apply {
                            background = bg(panel)
                            setPadding(dp(15), dp(12), dp(8), dp(12))
                        },
                        t = 6,
                    )
                var mask = k == "Password"
                val v = row.put(txt(if (mask) "••••••••••" else text, 16), -2, 0, weight = 1f)
                if (mask)
                    row.put(
                        txt("显示", 13, ink, true, true).apply {
                            setOnClickListener {
                                mask = !mask
                                v.text = if (mask) "••••••••••" else en.value(k)
                                this.text = if (mask) "显示" else "隐藏"
                            }
                        },
                        44,
                        46,
                    )
                row.put(icon("copy", "复制" + label, ink) { copy(text) }, 44, 42)
            }
            field("UserName", "用户名")
            field("Password", "密码")
            if (en.value("otp").isNotBlank()) {
                hint("动态验证码  ·  轻触复制", 20)
                refresh = codeRow(this, en.value("otp"))
            }
            field("URL", "网址")
            field("Notes", "备注")
            put(action("编辑账户", true) { editor(item) }, 53, t = 24)
            put(
                action("删除账户", false, ink) {
                    with(page("删除账户", onBack = { details(item) })) {
                        put(txt("删除「${en.title}」？", 22, ink, true), t = 20)
                        hint("这将同时移除该条目的密码和验证码。请先确认已有其他登录或恢复方式。")
                        put(
                            action("确认删除", false, ink) { save(book!!.withEntry(item, null, "")) },
                            54,
                            t = 25,
                        )
                    }
                },
                50,
                t = 10,
            )
        }
    }

    private fun save(db: Book) {
        work("正在加密保存", "保存失败，请检查可用空间", { store.save(db) }) {
            book = it
            query = ""
            folder = ""
            fav = false
            home()
        }
    }

    private fun editor(item: Row? = null, uri: String = "") {
        val e = item?.entry ?: Entry(uuid = UUID.randomUUID())
        val parsed = Uri.parse(uri)
        val label = parsed.lastPathSegment.orEmpty()
        val suggested =
            if (uri == "") "" else parsed.getQueryParameter("issuer") ?: label.substringBefore(':')
        val col =
            page(
                if (item == null) "添加账户" else "编辑账户",
                onBack = { if (item == null) home() else details(item) },
            )
        with(col) {
            val title = input("名称", "例如 GitHub", initial = e.value("Title").ifBlank { suggested })
            val user =
                input(
                    "用户名",
                    "邮箱或账号（可选）",
                    initial = e.value("UserName").ifBlank { label.substringAfter(':') },
                )
            val pw = input("密码", "仅保存验证码可留空", true, e.value("Password"))
            put(action("生成随机密码", false, ink) { generator(pw) }, 45, t = 9)
            val otp = input("动态验证码密钥", "Base32 或 otpauth://", true, uri.ifBlank { e.value("otp") })
            val group = input("分组", "个人", initial = item?.folder?.name ?: folder.ifBlank { "个人" })
            val url = input("网址", "https://", initial = e.value("URL"))
            val notes = input("备注", "可选", initial = e.value("Notes"))
            notes.setSingleLine(false)
            notes.maxLines = 3
            put(
                action("加密保存", true) {
                    val name = title.text.toString().trim()
                    val username = user.text.toString().trim()
                    if (name.isBlank()) {
                        toast("请填写名称")
                        return@action
                    }
                    val u =
                        runCatching { Codes.normalized(otp.text.toString(), name, username) }
                            .getOrNull()
                    if (u == null || u.isNotBlank() && !Codes.valid(u)) {
                        toast("请检查 TOTP 密钥、算法与格式")
                        return@action
                    }
                    if (
                        u != "" &&
                            book!!.rows().any { r ->
                                r.entry.uuid != e.uuid &&
                                    runCatching {
                                            Uri.parse(r.entry.value("otp"))
                                                .getQueryParameter("secret")
                                                ?.uppercase() ==
                                                Uri.parse(u)
                                                    .getQueryParameter("secret")
                                                    ?.uppercase()
                                        }
                                        .getOrDefault(false)
                            }
                    ) {
                        toast("此验证密钥已添加")
                        return@action
                    }
                    if (pw.text.isEmpty() && u == "" && notes.text.isBlank()) {
                        toast("请填写密码、验证密钥或备注")
                        return@action
                    }
                    val map = e.fields.toMutableMap()
                    map["Title"] = EntryValue.Plain(name)
                    map["UserName"] = EntryValue.Plain(username)
                    map["Password"] = hidden(pw.text.toString())
                    map["URL"] = EntryValue.Plain(url.text.toString())
                    map["Notes"] = hidden(notes.text.toString())
                    if (u == "") map.remove("otp") else map["otp"] = hidden(u)
                    if (u == "") tab = 0
                    save(
                        book!!.withEntry(
                            item,
                            e.copy(fields = EntryFields(map)),
                            group.text.toString().trim().ifBlank { "个人" },
                        )
                    )
                },
                54,
                t = 20,
            )
        }
    }

    private fun generator(target: EditText?) {
        val previous = (shell.parent as View)
        val originalBack = back
        val oldShell = shell
        val oldBody = body
        val oldShade = shade
        val oldStatus = status
        fun returnToForm() {
            if (target == null) {
                home()
                return
            }
            (previous.parent as? ViewGroup)?.removeView(previous)
            shell = oldShell
            body = oldBody
            shade = oldShade
            status = oldStatus
            back = originalBack
            setContentView(previous)
        }
        with(page("密码生成器", onBack = ::returnToForm)) {
            put(Emblem(this@Vault, "lock"), 112)
            val value =
                put(
                    txt("", 21, primaryInk, true, true).apply {
                        background = bg(panel)
                        typeface = Typeface.MONOSPACE
                        setPadding(dp(18), dp(18), dp(18), dp(18))
                    },
                    t = 8,
                )
            val length = put(txt("", 16, ink, true), 35, t = 20)
            val range =
                put(
                    SeekBar(this@Vault).apply {
                        max = 52
                        progress = 12
                    },
                    46,
                )
            val symbols =
                put(
                    CheckBox(this@Vault).apply {
                        text = "包含特殊符号"
                        isChecked = true
                        setTextColor(ink)
                    },
                    48,
                )
            fun roll() {
                length.text = "密码长度   ${12+range.progress}"
                value.text = generate(12 + range.progress, symbols.isChecked)
            }
            range.setOnSeekBarChangeListener(
                object : SeekBar.OnSeekBarChangeListener {
                    override fun onProgressChanged(s: SeekBar?, p: Int, u: Boolean) = roll()

                    override fun onStartTrackingTouch(s: SeekBar?) {}

                    override fun onStopTrackingTouch(s: SeekBar?) {}
                }
            )
            symbols.setOnCheckedChangeListener { _, _ -> roll() }
            roll()
            put(action("重新生成", false, ink) { roll() }, 52, t = 15)
            put(
                action(if (target == null) "复制密码" else "填入账户", true) {
                    if (target == null) copy(value.text.toString())
                    else {
                        target.setText(value.text)
                        returnToForm()
                    }
                },
                52,
                t = 10,
            )
        }
    }

    private fun settings() {
        with(page("设置", true)) {
            put(Emblem(this@Vault, "settings"), 112)
            put(txt("安全与备份", 23, ink, true), 40)
            hint("离开应用立即锁定，闲置 2 分钟自动锁定。", 4)
            put(
                action(if (bio.available()) "关闭生物识别" else "启用生物识别", false, ink) {
                    if (bio.available()) {
                        bio.disable()
                        settings()
                    } else passwordPage(false)
                },
                54,
                t = 20,
            )
            put(action("修改主密码") { passwordPage(true) }, 54, t = 10)
            put(action("导出加密备份  ·  KDBX", true) { choose(EXPORT) }, 54, t = 10)
            hint("请单独保存主密码。在新设备首次启动时选择恢复备份。修改主密码不会更改旧备份。")
            put(action("密码生成器") { generator(null) }, 52, t = 20)
            put(action("立即锁定", false, ink) { lock() }, 52, t = 10)
            hint("Rune Vault  ${BuildConfig.VERSION_NAME}   ·   本地离线", 20)
        }
    }

    private fun passwordPage(change: Boolean) {
        with(page(if (change) "修改主密码" else "启用生物识别", onBack = ::settings)) {
            hint(if (change) "修改后需要重新开启生物识别，建议重新备份。" else "设备安全设置变化后，可能需要用主密码重新开启。")
            val old = input("当前主密码", "", true)
            val next = if (change) input("新主密码", "至少 12 个字符", true) else null
            val again = if (change) input("确认新主密码", "", true) else null
            put(
                action("确认", true) {
                    val pw = old.text.toString()
                    val np = next?.text?.toString().orEmpty()
                    if (change && (np.trim().length < 12 || np != again!!.text.toString())) {
                        toast("新密码至少 12 个字符，且两次输入需一致")
                        return@action
                    }
                    work(
                        "正在验证",
                        "口令不符或保存失败",
                        {
                            val db = store.read(store.bytes(), creds(pw))
                            if (change) store.save(db.modifyCredentials { creds(np) } as Book)
                            else db
                        },
                    ) { db ->
                        if (change) {
                            book = db
                            bio.disable()
                            toast("已修改主密码")
                            settings()
                        } else bio.start(pw, { toast("未能启用，请检查系统生物识别设置") }) { settings() }
                    }
                },
                54,
                t = 24,
            )
        }
    }

    private fun addCode() {
        with(page("添加验证码", onBack = ::home)) {
            put(Emblem(this@Vault, "scan"), 132)
            put(txt("绑定动态验证码", 22, ink, true, true), 46)
            hint("请使用服务提供的 TOTP 二维码。密钥只保存在本机，不支持批量迁移码。")
            put(action("扫描二维码", true) { camera() }, 54, t = 20)
            put(action("从图片识别") { choose(PICK) }, 54, t = 10)
            put(action("手动输入密钥") { editor() }, 54, t = 10)
        }
    }

    private fun camera() {
        if (
            checkSelfPermission(android.Manifest.permission.CAMERA) !=
                PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(android.Manifest.permission.CAMERA), 77)
            return
        }
        with(page("扫描二维码", onBack = ::addCode)) {
            hint("对准身份验证器二维码，识别后检查名称并保存。")
            put(Lens(this@Vault) { if (book != null) scanned(it) }, 490, t = 16)
        }
    }

    override fun onRequestPermissionsResult(
        code: Int,
        permissions: Array<out String>,
        results: IntArray,
    ) {
        super.onRequestPermissionsResult(code, permissions, results)
        if (code == 77 && book != null) {
            if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) camera()
            else toast("可选择从图片识别或手动输入")
        }
    }

    private fun scanned(uri: String?) {
        if (uri == null || !Codes.valid(uri)) {
            toast("无法识别，请使用标准 TOTP 二维码")
            addCode()
            return
        }
        tab = 1
        editor(uri = uri)
    }

    private fun choose(which: Int) {
        val intent =
            Intent(
                if (which == EXPORT) Intent.ACTION_CREATE_DOCUMENT else Intent.ACTION_OPEN_DOCUMENT
            )
        intent.addCategory(Intent.CATEGORY_OPENABLE)
        intent.type =
            when (which) {
                PICK -> "image/*"
                EXPORT -> "application/octet-stream"
                else -> "*/*"
            }
        if (which == EXPORT) intent.putExtra(Intent.EXTRA_TITLE, "Rune-${LocalDate.now()}.kdbx")
        runCatching { startActivityForResult(intent, which) }.onFailure { toast("找不到系统文件选择器") }
    }

    @Deprecated("System document result")
    override fun onActivityResult(req: Int, result: Int, data: Intent?) {
        super.onActivityResult(req, result, data)
        if (result != RESULT_OK) return
        val u = data?.data ?: return
        if (u.scheme != "content") return
        when (req) {
            PICK -> {
                lock()
                pendingImage = u
                gate()
            }
            IMPORT -> {
                if (!store.exists()) {
                    restore = u
                    gate()
                }
            }
            EXPORT ->
                queue.execute {
                    val ok =
                        runCatching {
                                val bytes = store.bytes()
                                contentResolver.openOutputStream(u, "wt")!!.use { it.write(bytes) }
                                contentResolver.openInputStream(u)!!.use { input ->
                                    val check = ByteArray(bytes.size)
                                    java.io.DataInputStream(input).readFully(check)
                                    require(input.read() == -1 && check.contentEquals(bytes))
                                }
                            }
                            .isSuccess
                    runOnUiThread { toast(if (ok) "备份已导出并核对" else "未能核实备份，请重新导出") }
                }
        }
    }
}
