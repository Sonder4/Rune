package art.rune.cards;

import static android.opengl.EGL14.*;
import static android.opengl.GLES30.*;
import static java.lang.Math.*;

import android.content.Context;
import android.graphics.SurfaceTexture;
import android.opengl.*;
import android.util.Log;
import android.view.*;
import android.widget.FrameLayout;
import java.io.*;
import java.nio.*;
import java.util.*;
import org.json.*;

// TextureView is transparent. The render worker owns EGL, the textures and the Rust motion model.
final class Gpu extends TextureView implements TextureView.SurfaceTextureListener {
  static class Host extends FrameLayout {
    final Gpu gpu;
    Host(Context context) {
      super(context);
      setWillNotDraw(false);
      gpu = new Gpu(context);
      addView(gpu, -1, -1);
    }
    void place(float x, float y, float width, boolean visible) {
      Gpu g = gpu;
      if (g.cx != x || g.cy != y || g.bw != width) {
        g.cx = x;
        g.cy = y;
        g.bw = width;
        post(Foil::wake);
      }
      float alpha = visible && !g.failed ? 1 : 0;
      if (g.getAlpha() != alpha)
        g.setAlpha(alpha);
    }
  }
  volatile float cx, cy, bw;
  volatile boolean failed;
  private EGLDisplay display = EGL_NO_DISPLAY;
  private EGLContext context = EGL_NO_CONTEXT;
  private EGLSurface surface = EGL_NO_SURFACE;
  private int program;
  private FrameBudget budget = new FrameBudget();
  private int framebuffer, scaledTexture, upscale, bufferW, bufferH;
  private void target(int w, int h) {
    if (framebuffer == 0) {
      int[] ids = new int[1];
      glGenFramebuffers(1, ids, 0);
      framebuffer = ids[0];
      glGenTextures(1, ids, 0);
      scaledTexture = ids[0];
    }
    glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
    if (bufferW != w || bufferH != h) {
      glActiveTexture(GL_TEXTURE8);
      glBindTexture(GL_TEXTURE_2D, scaledTexture);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
      glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, null);
      glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, scaledTexture, 0);
      need(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE);
      bufferW = w;
      bufferH = h;
      Log.i("RuneGPU", "Motion buffer " + w + "x" + h);
    }
  }
  private final int[] textures = new int[8];
  private final Map<String, Integer> locations = new HashMap<>();
  private int uploaded = -1;
  private final float[] pose = new float[5], r = new float[9], rt = new float[9],
                        orbit = new float[48];
  private static ByteBuffer staging;
  Gpu(Context c) {
    super(c);
    setOpaque(false);
    setSurfaceTextureListener(this);
  }
  public void onSurfaceTextureAvailable(SurfaceTexture t, int w, int h) {
    Foil.worker.execute(() -> {
      try {
        init(t);
      } catch (Exception e) {
        fail(e);
      }
      Foil.ui.post(Foil::wake);
    });
  }
  public void onSurfaceTextureSizeChanged(SurfaceTexture t, int w, int h) {
    Foil.wake();
  }
  public void onSurfaceTextureUpdated(SurfaceTexture t) {}
  public boolean onSurfaceTextureDestroyed(SurfaceTexture t) {
    Foil.worker.execute(() -> {
      close();
      t.release();
    });
    return false;
  }
  void fail(Exception ex) {
    Log.w("RuneGPU", "Using software renderer", ex);
    failed = true;
    close();
    post(() -> setAlpha(0f));
  }
  void close() {
    if (display != EGL_NO_DISPLAY) {
      eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
      if (surface != EGL_NO_SURFACE)
        eglDestroySurface(display, surface);
      if (context != EGL_NO_CONTEXT)
        eglDestroyContext(display, context);
      eglTerminate(display);
    }
    display = EGL_NO_DISPLAY;
    surface = EGL_NO_SURFACE;
    context = EGL_NO_CONTEXT;
    framebuffer = scaledTexture = bufferW = bufferH = 0;
    uploaded = -1;
    locations.clear();
  }
  static void need(boolean ok) {
    if (!ok)
      throw new IllegalStateException("EGL " + eglGetError() + " GL " + glGetError());
  }
  void attach(int program, int type, String src) {
    int sh = glCreateShader(type);
    glShaderSource(sh, src);
    glCompileShader(sh);
    int[] status = new int[1];
    glGetShaderiv(sh, GL_COMPILE_STATUS, status, 0);
    if (status[0] == 0)
      throw new IllegalArgumentException(glGetShaderInfoLog(sh));
    glAttachShader(program, sh);
    glDeleteShader(sh);
  }
  void init(SurfaceTexture t) throws Exception {
    display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    int[] n = new int[2];
    need(eglInitialize(display, n, 0, n, 1));
    EGLConfig[] configs = new EGLConfig[1];
    need(eglChooseConfig(display,
             new int[] {EGL_RENDERABLE_TYPE, 64, EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RED_SIZE, 8,
                 EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE},
             0, configs, 0, 1, n, 0)
        && n[0] > 0);
    context = eglCreateContext(display, configs[0], EGL_NO_CONTEXT,
        new int[] {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE}, 0);
    surface = eglCreateWindowSurface(display, configs[0], t, new int[] {EGL_NONE}, 0);
    need(eglMakeCurrent(display, surface, surface, context));
    glGetIntegerv(GL_MAJOR_VERSION, n, 0);
    need(n[0] >= 3);
    glGetIntegerv(GL_MAX_TEXTURE_IMAGE_UNITS, n, 0);
    need(n[0] >= 9);
    glGetIntegerv(GL_MAX_TEXTURE_SIZE, n, 0);
    need(n[0] >= 2160);
    // Sample the motion texture in a normal draw pass. Some GLES implementations
    // present transparent frames when blitting an offscreen renderbuffer to a window.
    upscale = glCreateProgram();
    attach(upscale, GL_VERTEX_SHADER,
        "#version 300 es\nout vec2 uv;void main(){uv=vec2(gl_VertexID&1,gl_VertexID>>1)*2.;gl_Position=vec4(uv*2.-1.,0.,1.);}");
    attach(upscale, GL_FRAGMENT_SHADER,
        "#version 300 es\nprecision highp float; in vec2 uv; uniform sampler2D frame; out vec4 result; void main(){result=texture(frame,uv);}");
    glLinkProgram(upscale);
    glGetProgramiv(upscale, GL_LINK_STATUS, n, 0);
    if (n[0] == 0)
      throw new IllegalStateException(glGetProgramInfoLog(upscale));
    glUseProgram(upscale);
    glUniform1i(glGetUniformLocation(upscale, "frame"), 8);
    program = glCreateProgram();
    attach(program, GL_VERTEX_SHADER,
        "#version 300 es\nvoid main(){gl_Position=vec4(vec2(gl_VertexID&1,gl_VertexID>>1)*4.0-1.0,0.,1.);}");
    try (Scanner s = new Scanner(getContext().getAssets().open("card.frag"), "UTF-8")) {
      attach(program, GL_FRAGMENT_SHADER, s.useDelimiter("\\A").next());
    }
    glLinkProgram(program);
    glGetProgramiv(program, GL_LINK_STATUS, n, 0);
    if (n[0] == 0)
      throw new IllegalStateException(glGetProgramInfoLog(program));
    glUseProgram(program);
    glGenTextures(8, textures, 0);
    failed = false;
    Log.i("RuneGPU", "GLES ready: " + glGetString(GL_RENDERER));
  }
  int loc(String key) {
    return locations.computeIfAbsent(key, k -> glGetUniformLocation(program, "u_" + k));
  }
  void i(String k, int x) {
    glUniform1i(loc(k), x);
  }
  void f(String k, float x) {
    glUniform1f(loc(k), x);
  }
  static float[] values(JSONArray a, float... defaults) {
    if (a != null)
      for (int j = 0; j < defaults.length; j++) defaults[j] = (float) a.optDouble(j, defaults[j]);
    return defaults;
  }
  void color(JSONObject obj, String key, String uniform, float... d) {
    glUniform3fv(loc(uniform), 1, values(obj.optJSONArray(key), d), 0);
  }
  void upload(Viewer.Card card, int generation) {
    String[] names = {"bg", "mid", "fg", "depthNorm", "aux", "fgBevel", "propMask", "backTex"};
    if (staging == null)
      staging = ByteBuffer.allocateDirect(1080 * 2160 * 4);
    for (int j = 0; j < 8; j++) {
      staging.clear();
      int size = Foil.texture(staging, j);
      need(size >= 0);
      if (size == 0) {
        i("tier", 1);
        break;
      }
      int w = size >>> 16, h = size & 65535;
      glActiveTexture(GL_TEXTURE0 + j);
      glBindTexture(GL_TEXTURE_2D, textures[j]);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
      glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
      glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, staging);
      i(names[j], j);
      if (j == 7)
        i("tier", 2);
    }
    JSONObject s = card.scene == null ? new JSONObject() : card.scene;
    JSONObject p = s.optJSONObject("palette");
    if (p == null)
      p = new JSONObject();
    color(p, "edge_base", "edgeBase", .52f, .392f, .281f);
    color(p, "edge_spec", "edgeSpec", 1, .851f, .72f);
    color(p, "metal_tint", "metalTint", 1, .797f, .62f);
    color(p, "aura", "auraCol", .92f, .693f, .489f);
    color(p, "sand1", "sandCol1", 1, .723f, .48f);
    color(p, "sand2", "sandCol2", .98f, .744f, .655f);
    color(p, "part1", "partCol1", 1, .723f, .48f);
    color(p, "part2", "partCol2", .98f, .744f, .655f);
    JSONArray seq = p.optJSONArray("sequins");
    float[] colors = new float[12];
    for (int j = 0; j < 4; j++)
      System.arraycopy(
          values(seq == null ? null : seq.optJSONArray(j), 1, .8f, .55f), 0, colors, j * 3, 3);
    glUniform3fv(loc("seqCols[0]"), 4, colors, 0);
    glUniform2fv(loc("astroCenter"), 1, values(s.optJSONArray("astrolabe_center"), .5f, .3f), 0);
    glUniform4fv(loc("faceLock"), 1, values(s.optJSONArray("face_box"), .4f, .2f, .6f, .35f), 0);
    JSONObject motif = s.optJSONObject("motion_motif"), bo = s.optJSONObject("breakout");
    i("motifKind", motif == null ? -1 : motif.optInt("kind_id", -1));
    i("breakoutOn", bo != null && bo.optBoolean("enabled") ? 1 : 0);
    JSONArray glints = s.optJSONArray("glints");
    int count = glints == null ? 0 : min(16, glints.length());
    float[] gs = new float[64];
    for (int j = 0; j < count; j++) {
      JSONObject g = glints.optJSONObject(j);
      if (g == null)
        continue;
      gs[j * 4] = (float) g.optDouble("x", 0);
      gs[j * 4 + 1] = (float) g.optDouble("y", 0);
      gs[j * 4 + 2] = (float) g.optDouble("size", 0);
      float ph = (float) g.optDouble("phase", 0);
      String k = g.optString("kind");
      gs[j * 4 + 3] = k.equals("bg_star") ? -.1f - ph
          : k.equals("frame")             ? .6f + ph
                                          : .1f + .3f * ph;
    }
    glUniform4fv(loc("glints[0]"), 16, gs, 0);
    i("glintCount", count);
    f("holoGain", card.gain);
    i("transparent", 1);
    i("bgMode", 2); // Match the desktop viewer on white.
    need(glGetError() == GL_NO_ERROR);
    uploaded = generation;
  }
  void orient(float w) {
    double yaw = toRadians(pose[0]), pitch = toRadians(pose[1]), local = toDegrees(asin(sin(yaw)));
    double norm = max(-1, min(1, local / 24)), roll = toRadians(1.6 * norm);
    float hover = (float) (-.019 * w * 4 / 3 * norm);
    double cy = cos(yaw), sy = sin(yaw), cx = cos(pitch), sx = sin(pitch), cz = cos(roll),
           sz = sin(roll);
    r[0] = (float) (cz * cy - sz * sx * sy);
    r[1] = (float) (sz * cy + cz * sx * sy);
    r[2] = (float) (-cx * sy);
    r[3] = (float) (-sz * cx);
    r[4] = (float) (cz * cx);
    r[5] = (float) sx;
    r[6] = (float) (cz * sy + sz * sx * cy);
    r[7] = (float) (sz * sy - cz * sx * cy);
    r[8] = (float) (cx * cy);
    for (int j = 0; j < 9; j++) rt[j] = r[j % 3 * 3 + j / 3];
    glUniformMatrix3fv(loc("R"), 1, false, r, 0);
    glUniformMatrix3fv(loc("RT"), 1, false, rt, 0);
    f("yaw", (float) local);
    f("pitch", pose[1]);
    f("time", pose[2]);
    f("hoverY", hover);
    f("alpha", pose[4]);
    for (int j = 0; j < 12; j++) {
      double t = pose[2] + j * PI / 6, s = sin(t), c = cos(t), z = .135 * s, x = .445 * c,
             y = .11 + .21 * s - .19 * c;
      double scale = 3.8 * w / (3.8 - r[2] * x - r[5] * y - r[8] * z), dx = -.445 * s,
             dy = .21 * c + .19 * s, dz = .135 * c;
      orbit[j * 4] = (float) ((r[0] * x + r[3] * y + r[6] * z) * scale);
      orbit[j * 4 + 1] = (float) ((r[1] * x + r[4] * y + r[7] * z + hover / w) * scale);
      orbit[j * 4 + 2] = (float) min(1, max(0, (.06 - z) / .08));
      orbit[j * 4 + 3] =
          (float) atan2(r[1] * dx + r[4] * dy + r[7] * dz, r[0] * dx + r[3] * dy + r[6] * dz);
    }
    glUniform4fv(loc("orbit[0]"), 12, orbit, 0);
  }
  int render(Viewer.Card card, int generation, float dt) {
    if (failed || surface == EGL_NO_SURFACE || bw < 1)
      return -1;
    try {
      need(eglMakeCurrent(display, surface, surface, context));
      int[] size = new int[1];
      need(eglQuerySurface(display, surface, EGL_HEIGHT, size, 0));
      int w = round(bw / .78f), h = w * 4 / 3, x = round(cx - w * .5f),
          y = size[0] - round(cy + h * .5f);
      if (generation != uploaded) {
        upload(card, generation);
        Log.i("RuneGPU", "Viewport " + w + "x" + h + " face " + round(bw));
      }
      int flags = Foil.pose(pose, dt);
      if (flags < 0)
        return -1;
      float scale = budget.scale((flags & 2) != 0, dt);
      int x0 = x, y0 = y, w0 = w, h0 = h;
      glClearColor(0, 0, 0, 0);
      if (scale < 1) {
        glClear(GL_COLOR_BUFFER_BIT);
        x = y = 0;
        w = round(w * scale);
        h = round(h * scale);
        target(w, h);
      }
      float width = bw * pose[3] * scale;
      glViewport(x, y, w, h);
      glClearColor(0, 0, 0, 0);
      glClear(GL_COLOR_BUFFER_BIT);
      glUniform2f(loc("offset"), x, y);
      glUniform2f(loc("res"), w, h);
      glUniform2f(loc("cardSize"), width, width * 4 / 3);
      f("dCam", 3.8f * width);
      orient(width);
      glDrawArrays(GL_TRIANGLES, 0, 3);
      if (scale < 1) {
        glBindFramebuffer(GL_FRAMEBUFFER, 0);
        glViewport(x0, y0, w0, h0);
        glUseProgram(upscale);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        glUseProgram(program);
      }
      need(glGetError() == GL_NO_ERROR && eglSwapBuffers(display, surface));
      return flags;
    } catch (Exception e) {
      fail(e);
      return -1;
    }
  }
}
