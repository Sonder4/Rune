package art.rune.cards;
import android.graphics.*;
import android.os.*;
import android.view.*;
import java.io.*;
import java.nio.*;
import java.util.concurrent.*;
import org.json.*;

// One render thread owns the native scene. The activity and overlay share the last published frame.
final class Foil {
  static {
    System.loadLibrary("runefoil");
  }
  static final ExecutorService worker = Executors.newSingleThreadExecutor();
  static final Handler ui = new Handler(Looper.getMainLooper());
  static native int load(byte[] header, byte[][] images);
  static native void event(int kind, float x, float y);
  static native int pose(float[] pose, float dt);
  static native int texture(ByteBuffer out, int layer);
  static native int draw(ByteBuffer output, int width, float dt);
  static Viewer.Card current;
  static View main, overlay;
  static Bitmap frame;
  static boolean reverse, running, dirty;
  static int epoch, owners;
  private static long last;
  private static ByteBuffer pixels;
  private static int resolution = 384;
  static void attach(View v, boolean floating) {
    if (floating)
      overlay = v;
    else
      main = v;
    if (frame == null || running)
      wake();
    else
      tick(true);
  }
  static void detach(View v) {
    if (main == v)
      main = null;
    if (overlay == v)
      overlay = null;
    wake();
  }
  static void releaseIfUnused() {
    if (owners > 0 || main != null || overlay != null || Floating.pending)
      return;
    epoch++;
    current = null;
    frame = null;
    worker.execute(() -> {
      event(5, 0, 0);
      pixels = null;
    });
  }
  static void present(Viewer.Card c) throws Exception {
    JSONObject scene = new JSONObject();
    scene.put("scene", c.scene);
    scene.put("holo_gain", c.gain);
    int rgb = load(scene.toString().getBytes("UTF-8"), c.images);
    if (rgb < 0)
      throw new IOException();
    c.images = null;

    c.accent = 0xff000000 | rgb;
    last = 0;
  }
  static void changed(Viewer.Card c) {
    current = c;
    frame = null;
    reverse = false;
    epoch++;
    wake();
  }
  static void input(int kind, float x, float y) {
    worker.execute(() -> event(kind, x, y));
    wake();
  }
  static void wake() {
    dirty = true;
    if (!running)
      tick(false);
  }
  static void tick(boolean fine) {
    if (current == null || (overlay == null && main == null)) {
      running = false;
      return;
    }
    int generation = epoch;
    boolean small = overlay != null;
    Gpu gpu = ((Gpu.Host) (small ? overlay : main)).gpu;
    Viewer.Card card = current;
    running = true;
    dirty = false;
    worker.execute(() -> {
      int w = fine ? (small ? 672 : 1008) : Math.min(resolution, small ? 336 : 528);
      int h = w * 4 / 3;
      long now = SystemClock.uptimeMillis();
      float dt = last == 0 ? .045f : Math.min(.1f, (now - last) * .001f);
      last = now;
      int hardware = gpu.render(card, generation, dt);
      if (hardware >= 0) {
        ui.post(() -> {
          boolean side = (hardware & 1) != 0;
          if (generation == epoch) {
            boolean refresh = frame != null || reverse != side;
            reverse = side;
            frame = null;
            if (refresh && main != null)
              main.invalidate();
            if (refresh && overlay != null)
              overlay.invalidate();
          }
          if (dirty || (hardware & 2) == 0) {
            ui.postDelayed(() -> tick(false), Math.max(0, 16 - (SystemClock.uptimeMillis() - now)));
          } else
            running = false;
        });
        return;
      }
      if (pixels == null || pixels.capacity() < w * h * 4)
        pixels = ByteBuffer.allocateDirect(w * h * 4);
      pixels.clear();
      int flags = draw(pixels, w, dt);
      long cost = SystemClock.uptimeMillis() - now;
      if (!fine) {
        if (cost > 46)
          resolution = Math.max(336, resolution - 48);
        else if (cost < 22)
          resolution = Math.min(528, resolution + 24);
      }
      ui.post(() -> {
        if (flags >= 0 && generation == epoch) {
          if (frame == null || frame.getWidth() != w)
            frame = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
          frame.copyPixelsFromBuffer(pixels);
          reverse = (flags & 1) != 0;
          if (overlay != null)
            overlay.invalidate();
          if (main != null && overlay == null)
            main.invalidate();
        }
        boolean settled = (flags & 2) != 0;
        if (dirty || (flags >= 0 && (!settled || !fine))) {
          ui.postDelayed(() -> tick(settled && !dirty), Math.max(0, 30 - cost));
        } else
          running = false;
      });
    });
  }
  static void paint(Canvas canvas, RectF face, Paint p) {
    if (frame == null)
      return;
    float x = face.width() * .5f / .78f, y = x * 4 / 3;
    p.setColor(Color.WHITE);
    canvas.drawBitmap(frame, null,
        new RectF(face.centerX() - x, face.centerY() - y, face.centerX() + x, face.centerY() + y),
        p);
  }
  static void pointer(int kind, float x, float y, RectF face) {
    input(kind, 280 + (x - face.centerX()) * 330 / face.width(),
        298 + (y - face.centerY()) * 330 / face.width());
  }
}
