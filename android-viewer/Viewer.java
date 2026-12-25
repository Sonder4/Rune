package art.rune.cards;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.net.Uri;
import android.os.*;
import android.provider.Settings;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.util.*;
import java.util.concurrent.*;
import org.json.*;

public class Viewer extends Activity {
  final ExecutorService worker = Foil.worker;
  Stage stage;
  Uri current;
  int generation;
  boolean loading;
  String error;
  static class Card {
    byte[][] images;
    JSONObject scene;
    String title = "月落群山", subtitle = "示例闪卡  ·  轻触翻面，拖动看流光";
    float gain = 1;
  }
  byte[] art(int id) throws IOException {
    try (InputStream in = getResources().openRawResource(id)) {
      ByteArrayOutputStream data = new ByteArrayOutputStream();
      byte[] b = new byte[8192];
      int n;
      while ((n = in.read(b)) > 0) data.write(b, 0, n);
      return data.toByteArray();
    }
  }
  boolean awaiting;
  void toggle() {
    if (Floating.active != null) {
      stopService(new Intent(this, Floating.class));
      return;
    }
    if (loading || Foil.current == null || Floating.pending)
      return;
    if (!Settings.canDrawOverlays(this)) {
      awaiting = true;
      try {
        startActivity(new Intent(
            Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:" + getPackageName())));
      } catch (ActivityNotFoundException e) {
        awaiting = false;
        error = "请在系统设置中允许 Rune 显示在其他应用上层";
        stage.invalidate();
      }
      return;
    }
    error = null;
    Floating.pending = true;
    try {
      startForegroundService(new Intent(this, Floating.class));
    } catch (RuntimeException e) {
      Floating.pending = false;
      error = "系统阻止了悬浮窗，请检查权限";
      stage.invalidate();
    }
  }
  @Override
  protected void onResume() {
    super.onResume();
    Foil.attach(stage, false);
    stage.invalidate();
    if (awaiting) {
      awaiting = false;
      if (Settings.canDrawOverlays(this))
        stage.post(this::toggle);
      else {
        error = "需允许 Rune 闪卡显示在其他应用上层";
        stage.invalidate();
      }
    }
  }
  @Override
  protected void onPause() {
    Foil.detach(stage);
    super.onPause();
  }
  @Override
  public void onCreate(Bundle b) {
    super.onCreate(b);
    Foil.owners++;

    stage = new Stage();
    setContentView(stage);
    if (Foil.current == null)
      open(null);
    if (b != null && b.containsKey("uri"))
      open(Uri.parse(b.getString("uri")));
    else
      receive(getIntent());
  }
  @Override
  protected void onSaveInstanceState(Bundle b) {
    super.onSaveInstanceState(b);
    if (current != null)
      b.putString("uri", current.toString());
  }
  @Override
  protected void onDestroy() {
    generation++;
    Foil.owners--;
    Foil.releaseIfUnused();
    super.onDestroy();
  }
  @Override
  protected void onNewIntent(Intent i) {
    super.onNewIntent(i);
    setIntent(i);
    receive(i);
  }
  void receive(Intent i) {
    if (Intent.ACTION_VIEW.equals(i.getAction()) && i.getData() != null)
      open(i.getData());
    if (Intent.ACTION_SEND.equals(i.getAction())) {
      Object data = i.getParcelableExtra(Intent.EXTRA_STREAM);
      if (data instanceof Uri)
        open((Uri) data);
    }
  }
  void pick() {
    startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                               .addCategory(Intent.CATEGORY_OPENABLE)
                               .setType("*/*"),
        1);
  }
  @Override
  public void onActivityResult(int request, int result, Intent i) {
    if (result == RESULT_OK && i != null)
      open(i.getData());
  }
  void open(Uri uri) {
    int id = ++generation;
    loading = true;
    error = null;
    stage.invalidate();
    worker.execute(() -> {
      Card card = null;
      String message = "文件无效或损坏，请选择 .runecard 闪卡";
      try {
        Card c;
        if (uri == null) {
          c = new Card();
          c.images = new byte[][] {art(R.drawable.luna), art(R.drawable.reverse)};
        } else {
          if (!("content".equals(uri.getScheme()) || "file".equals(uri.getScheme())))
            throw new IOException();
          try (
              DataInputStream in = new DataInputStream(getContentResolver().openInputStream(uri))) {
            c = read(in);
          }
        }
        Foil.present(c);
        card = c;
      } catch (SecurityException | FileNotFoundException e) {
        message = "无法读取，请点「打开闪卡」重新选择";
      } catch (UnsupportedOperationException e) {
        message = "闪卡版本过新，请更新应用";
      } catch (Exception e) { /* Do not log card contents. */
      }
      Card ready = card;
      String failure = message;
      runOnUiThread(() -> {
        if (isDestroyed())
          return;
        if (ready != null)
          Foil.changed(ready);
        if (id != generation)
          return;
        loading = false;
        if (ready == null)
          error = failure;
        else {
          current = uri;
          stage.setContentDescription(ready.title + "，轻触翻面，拖动旋转");
        }
        stage.invalidate();
      });
    });
  }
  static void check(boolean ok) throws IOException {
    if (!ok)
      throw new IOException();
  }
  static Card read(DataInputStream in) throws Exception {
    check(in.readLong() == 0x52554e4543415244L);
    int version = Integer.reverseBytes(in.readInt());
    if (version < 0 || version > 1)
      throw new UnsupportedOperationException();
    int n = Integer.reverseBytes(in.readInt());
    check(n > 0 && n <= 1048576);
    byte[] header = new byte[n];
    in.readFully(header);
    JSONObject h = new JSONObject(new String(header, "UTF-8"));
    JSONArray layers = h.getJSONArray("layers");
    check(layers.length() <= 32);
    TreeMap<Long, JSONObject> sorted = new TreeMap<>();
    Set<String> names = new HashSet<>();
    for (int i = 0; i < layers.length(); i++) {
      JSONObject layer = layers.getJSONObject(i);
      check(names.add(layer.getString("name")));
      check(sorted.put(layer.getLong("offset"), layer) == null);
    }
    check(names.containsAll(
        Arrays.asList("bg", "mid", "fg", "depthNorm", "aux", "fgBevel", "propMask")));
    Card c = new Card();
    List<String> order =
        Arrays.asList("bg", "mid", "fg", "depthNorm", "aux", "fgBevel", "propMask", "back");
    c.images = new byte[names.contains("back") ? 8 : 7][];
    c.scene = h.optJSONObject("scene");
    long pos = 0;
    byte[] skip = new byte[16384];
    for (Map.Entry<Long, JSONObject> entry : sorted.entrySet()) {
      long start = entry.getKey(), size = entry.getValue().getLong("length");
      check(start >= pos && start <= 67108864 && size > 0 && size <= 16777216
          && start + size <= 67108864);
      while (pos < start) {
        int count = (int) Math.min(start - pos, skip.length);
        in.readFully(skip, 0, count);
        pos += count;
      }
      String key = entry.getValue().getString("name");
      if (order.contains(key)) {
        byte[] bytes = new byte[(int) size];
        in.readFully(bytes);
        c.images[order.indexOf(key)] = bytes;
        pos += size;
      } else {
        for (long left = size; left > 0; left -= skip.length)
          in.readFully(skip, 0, (int) Math.min(skip.length, left));
        pos += size;
      }
    }
    c.title = h.optString("title", "").trim();
    if (c.title.isEmpty())
      c.title = "未命名闪卡";
    c.subtitle = h.optString("headline", "") + "   " + h.optString("subline", "");
    c.subtitle = c.subtitle.trim();
    if (c.subtitle.isEmpty())
      c.subtitle = "轻触翻面，拖动看流光";
    c.gain = (float) Math.max(0, Math.min(2, h.optDouble("holo_gain", 1)));
    return c;
  }
  // Keep the 3D canvas transparent. Native controls sit above it and remain accessible.
  class Stage extends Gpu.Host {
    final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);
    final RectF face = new RectF();
    final float density = getResources().getDisplayMetrics().density;
    final LinearLayout bar = row(), details = new LinearLayout(Viewer.this);
    final TextView title = label(22, true), side = label(13, false), caption = label(14, false);
    final Button open = button("打开闪卡", false), flip = button("翻面", false);
    final Button lift = button("飞出到桌面", true);
    final View rule = new View(Viewer.this);
    boolean dragging, moved;
    float startX, startY;
    int dp(int size) {
      return Math.round(size * density);
    }
    LinearLayout row() {
      LinearLayout b = new LinearLayout(Viewer.this);
      b.setGravity(Gravity.CENTER_VERTICAL);
      return b;
    }
    TextView label(int size, boolean bold) {
      TextView v = new TextView(Viewer.this);
      v.setTextSize(size);
      v.setTextColor(getColor(bold ? R.color.ink : R.color.muted));
      if (bold)
        v.setTypeface(Typeface.DEFAULT_BOLD);
      v.setEllipsize(android.text.TextUtils.TruncateAt.END);
      v.setMaxLines(1);
      return v;
    }
    Button button(String text, boolean primary) {
      Button btn = new Button(Viewer.this);
      btn.setText(text);
      btn.setAllCaps(false);
      btn.setBackgroundResource(primary ? R.drawable.rune_primary : R.drawable.rune_secondary);
      btn.setTextColor(primary ? Color.WHITE : getColor(R.color.ink));
      btn.setTextSize(15);
      btn.setTypeface(primary ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
      btn.setStateListAnimator(null);
      btn.setMinWidth(0);
      btn.setMinimumWidth(0);
      btn.setPadding(0, 0, 0, 0);
      btn.setSingleLine();
      return btn;
    }
    Stage() {
      super(Viewer.this);
      setBackgroundColor(Color.WHITE);
      setClickable(true);
      ImageView dog = new ImageView(Viewer.this);
      dog.setImageResource(R.drawable.rune_dog);
      dog.setOutlineProvider(new ViewOutlineProvider() {
        @Override
        public void getOutline(View view, Outline out) {
          out.setRoundRect(0, 0, view.getWidth(), view.getHeight(), dp(7));
        }
      });
      dog.setClipToOutline(true);
      bar.addView(dog, dp(31), dp(31));
      TextView brand = label(19, true);
      brand.setText("RuneCard");
      brand.setPadding(dp(10), 0, 0, 0);
      bar.addView(brand, new LinearLayout.LayoutParams(0, -2, 1));
      open.setTextSize(14);
      bar.addView(open, dp(94), dp(40));
      addView(bar);
      rule.setBackgroundColor(getColor(R.color.line));
      addView(rule);
      details.setOrientation(LinearLayout.VERTICAL);
      details.setGravity(Gravity.CENTER_VERTICAL);
      LinearLayout heading = row();
      heading.addView(title, new LinearLayout.LayoutParams(0, -2, 1));
      side.setPadding(dp(12), 0, 0, 0);
      heading.addView(side);
      details.addView(heading, -1, -2);
      caption.setMaxLines(2);
      caption.setMinLines(2);
      caption.setPadding(0, dp(5), 0, dp(14));
      details.addView(caption, -1, -2);
      LinearLayout actions = row();
      actions.addView(lift, new LinearLayout.LayoutParams(0, dp(48), 1));
      LinearLayout.LayoutParams flipParams = new LinearLayout.LayoutParams(dp(90), dp(48));
      flipParams.leftMargin = dp(10);
      actions.addView(flip, flipParams);
      details.addView(actions, -1, -2);
      addView(details);
      open.setOnClickListener(v -> pick());
      lift.setOnClickListener(v -> toggle());
      flip.setOnClickListener(v -> performClick());
      setOnApplyWindowInsetsListener((v, insets) -> {
        setPadding(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
            insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
        return insets;
      });
    }
    void position(View v, int x, int y, int width, int height) {
      v.measure(MeasureSpec.makeMeasureSpec(Math.max(0, width), MeasureSpec.EXACTLY),
          MeasureSpec.makeMeasureSpec(Math.max(0, height), MeasureSpec.EXACTLY));
      v.layout(x, y, x + width, y + height);
    }
    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
      int width = r - l, height = b - t;
      position(gpu, 0, 0, width, height);
      int x = getPaddingLeft(), y = getPaddingTop(), w = width - x - getPaddingRight(),
          h = height - y - getPaddingBottom();
      boolean wide = w > h && w >= dp(570);
      int gutter = dp(22), barH = dp(66), panelH = Math.min(dp(184), h / 3);
      int split = wide ? w - Math.min(dp(420), Math.max(dp(270), w * 43 / 100)) : 0;
      int span = Math.min(w - split - 2 * gutter, dp(492));
      int left = x + split + (w - split - span) / 2;
      position(bar, left, y, span, barH);
      int bottom = y + h;
      if (wide) {
        position(rule, x + split, y + dp(22), 1, h - dp(44));
        position(details, left, y + barH, span, h - barH);
      } else {
        position(rule, left, bottom - panelH, span, 1);
        position(details, left, bottom - panelH, span, panelH);
      }
      float aw = wide ? split : w, ah = wide ? h : h - panelH - barH;
      float cx = x + aw / 2, cy = y + (wide ? 0 : barH) + ah / 2;
      float bw = Math.max(1, Math.min(dp(445), Math.min(aw * .78f, ah * .607f)));
      face.set(cx - bw / 2, cy - bw * 2 / 3, cx + bw / 2, cy + bw * 2 / 3);
      place(cx, cy, bw, Floating.active == null);
    }
    void update(TextView v, String s) {
      if (!android.text.TextUtils.equals(v.getText(), s))
        v.setText(s);
    }
    @Override
    public void onDraw(Canvas canvas) {
      Card card = Foil.current;
      boolean floating = Floating.active != null;
      boolean ready = card != null && !loading;
      update(title, card == null ? "RuneCard" : card.title);
      update(side, floating ? "已悬浮" : Foil.reverse ? "背面" : "正面");
      update(caption,
          loading             ? "正在展开闪卡…"
              : error != null ? error
              : floating      ? "返回桌面继续查看，轻触 × 收回。"
              : card == null  ? "请选择闪卡"
                              : card.subtitle);
      update(lift, floating ? "收回闪卡" : "飞出到桌面");
      lift.setEnabled(ready || floating);
      flip.setEnabled(ready && !floating);
      flip.setAlpha(flip.isEnabled() ? 1f : .42f);
      place(face.centerX(), face.centerY(), face.width(), !floating);
      if (!floating)
        Foil.paint(canvas, face, paint);
    }
    @Override
    public boolean onTouchEvent(MotionEvent e) {
      float x = e.getX(), y = e.getY();
      switch (e.getActionMasked()) {
        case MotionEvent.ACTION_DOWN:
          if (Floating.active != null || Foil.current == null || !face.contains(x, y))
            return false;
          dragging = true;
          moved = false;
          startX = x;
          startY = y;
          Foil.pointer(1, x, y, face);
          break;
        case MotionEvent.ACTION_MOVE:
          if (dragging) {
            moved |= Math.hypot(x - startX, y - startY) > dp(7);
            if (moved)
              Foil.pointer(0, x, y, face);
          }
          break;
        case MotionEvent.ACTION_UP:
          if (dragging) {
            Foil.pointer(2, x, y, face);
            if (!moved)
              performClick();
          }
          // Clear desktop hover after the last touch.
        case MotionEvent.ACTION_CANCEL:
          if (dragging)
            Foil.pointer(3, x, y, face);
          dragging = false;
          break;
      }
      return true;
    }
    @Override
    public boolean performClick() {
      super.performClick();
      if (Floating.active == null)
        Foil.input(4, 0, 0);
      return true;
    }
  }
}
