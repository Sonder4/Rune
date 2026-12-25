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
    int accent = 0xff7763bc;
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
    getWindow().setStatusBarColor(0xff100f19);
    getWindow().setNavigationBarColor(0xff100f19);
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
  class Stage extends Gpu.Host {
    Paint p = new Paint(3);
    RectF face = new RectF(), openButton = new RectF(), flipButton = new RectF(),
          floatButton = new RectF();
    float density = getResources().getDisplayMetrics().density, x0, y0;
    int target;
    boolean moved;
    Stage() {
      super(Viewer.this);
      setClickable(true);
    }
    void flip() {
      Foil.input(4, 0, 0);
    }
    void label(Canvas canvas, String text, float x, float y, float size, int color, boolean bold,
        float width) {
      p.setColor(color);
      p.setTextSize(size);
      p.setTextAlign(Paint.Align.CENTER);
      p.setTypeface(bold ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
      if (p.measureText(text) > width)
        text = text.substring(0, p.breakText(text, true, width - size, null)) + "…";
      canvas.drawText(text, x, y - (p.descent() + p.ascent()) / 2, p);
    }
    void star(Canvas canvas, float x, float y, float r) {
      Path s = new Path();
      s.moveTo(x, y - r);
      s.quadTo(x, y, x + r, y);
      s.quadTo(x, y, x, y + r);
      s.quadTo(x, y, x - r, y);
      s.quadTo(x, y, x, y - r);
      canvas.drawPath(s, p);
    }
    @Override
    public void onDraw(Canvas canvas) {
      Card card = Foil.current == null ? new Card() : Foil.current;
      float d = density, w = getWidth() / d, h = getHeight() / d;
      canvas.save();
      canvas.scale(d, d);
      float top =
          getRootWindowInsets() == null ? 0 : getRootWindowInsets().getSystemWindowInsetTop() / d;
      float bottom = getRootWindowInsets() == null
          ? 0
          : getRootWindowInsets().getSystemWindowInsetBottom() / d;
      canvas.translate(0, top);
      h -= top + bottom;
      boolean landscape = w > h;
      float cx = landscape ? w * .28f : w / 2, cy = landscape ? h * .5f : h * .46f;
      float bw = Math.min(landscape ? w * .43f : w * .79f, landscape ? h * .62f : (h - 242) * .75f);
      bw = Math.max(80, Math.min(bw, 490));
      float bh = bw * 4 / 3;
      face.set(cx - bw / 2, cy - bh / 2, cx + bw / 2, cy + bh / 2);
      place(cx * d, (cy + top) * d, bw * d, Floating.active == null);
      canvas.drawColor(0xff100f19);
      p.setShader(new RadialGradient(
          cx, cy, w * .81f, 0x88000000 | (card.accent & 0xffffff), 0, Shader.TileMode.CLAMP));
      canvas.drawRect(0, 0, w, h, p);
      p.setShader(null);
      Random rng = new Random(94);
      for (int i = 0; i < 80; i++) {
        p.setColor(0x55ffe9cb);
        star(canvas, rng.nextFloat() * w, rng.nextFloat() * h, i % 10 == 0 ? 4 : 1);
      }
      float mx = landscape ? w * .76f : cx, span = Math.min(landscape ? w * .4f : w - 48, 420);
      float bar = landscape ? h * .16f : Math.min(44, h * .061f);
      float left = mx - span / 2, right = mx + span / 2;
      p.setColor(0xffffdda1);
      star(canvas, left + 9, bar, 12);
      star(canvas, left + 18, bar - 8, 4);
      label(canvas, "Rune", left + 53, bar, 21, 0xfffff4e3, true, 63);
      label(canvas, Foil.reverse ? "背  面   /   02" : "正  面   /   01", right - 36, bar, 11,
          0xffded8e5, false, 80);
      if (Floating.active == null)
        Foil.paint(canvas, face, p);

      float y = landscape ? h * .44f : (face.bottom + h - 89) / 2 - 12;
      label(canvas, card.title, mx, y, 24, 0xfffff6e8, true, span);
      String line = Floating.active != null ? "按 Home 键返回桌面，轻触 × 收回"
          : loading                         ? "正在展开闪卡…"
          : error != null                   ? error
                                            : card.subtitle;
      label(
          canvas, line, mx, y + 34, 13, error != null ? 0xffffaa91 : 0xffcec7dc, false, span + 12);
      float base = landscape ? h * .79f : h - 52;
      openButton.set(left, base - 26, left + span * .43f, base + 26);
      flipButton.set(openButton.right + 8, base - 26, left + span * .69f, base + 26);
      floatButton.set(flipButton.right + 8, base - 26, right, base + 26);
      p.setColor(0xffffe2af);
      canvas.drawRoundRect(openButton, 26, 26, p);
      p.setColor(0xff302d40);
      canvas.drawRoundRect(flipButton, 26, 26, p);
      p.setColor(0xff473b59);
      canvas.drawRoundRect(floatButton, 26, 26, p);
      label(canvas, "＋ 打开闪卡", openButton.centerX(), base, 15, 0xff2b2030, true,
          openButton.width());
      label(
          canvas, "↻ 翻面", flipButton.centerX(), base, 14, 0xfffff5e8, false, flipButton.width());
      label(canvas, Floating.active == null ? "↗ 悬浮" : "↙ 收回", floatButton.centerX(), base, 14,
          0xffffe2b2, true, floatButton.width());
      canvas.restore();
    }
    @Override
    public boolean onTouchEvent(MotionEvent e) {
      float x = e.getX() / density,
            y = (e.getY() - getRootWindowInsets().getSystemWindowInsetTop()) / density;
      switch (e.getActionMasked()) {
        case MotionEvent.ACTION_DOWN:
          x0 = x;
          y0 = y;
          moved = false;
          target = Floating.active == null && face.contains(x, y) ? 1
              : openButton.contains(x, y)                         ? 2
              : flipButton.contains(x, y)                         ? 3
              : floatButton.contains(x, y)                        ? 4
                                                                  : 0;
          if (target == 1)
            Foil.pointer(1, x, y, face);
          break;
        case MotionEvent.ACTION_MOVE:
          if (Math.hypot(x - x0, y - y0) > 7)
            moved = true;
          if (target == 1) {
            if (moved)
              Foil.pointer(0, x, y, face);
          }
          break;
        case MotionEvent.ACTION_UP:
          if (target == 1)
            Foil.pointer(2, x, y, face);
          if (!moved) {
            if (target == 4)
              toggle();
            if (target == 2)
              pick();
            if (target == 1 || target == 3)
              performClick();
          }
        case MotionEvent.ACTION_CANCEL:
          if (target == 1)
            Foil.pointer(3, x, y, face);
          target = 0;
          invalidate();
          break;
      }
      return true;
    }
    @Override
    public boolean performClick() {
      super.performClick();
      flip();
      return true;
    }
  }
}
