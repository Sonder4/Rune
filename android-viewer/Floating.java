package art.rune.cards;
import android.app.*;
import android.content.*;
import android.graphics.*;
import android.os.*;
import android.provider.Settings;
import android.view.*;
import android.widget.Toast;

public class Floating extends Service {
  static Floating active;
  static boolean pending;
  WindowManager wm;
  WindowManager.LayoutParams lp;
  Panel panel;
  float d;
  @Override
  public IBinder onBind(Intent intent) {
    return null;
  }
  @Override
  public int onStartCommand(Intent intent, int flags, int id) {
    pending = false;
    if ("close".equals(intent.getAction())) {
      stopSelf();
      return START_NOT_STICKY;
    }
    if (active != null)
      return START_NOT_STICKY;
    try {
      NotificationManager notifications = getSystemService(NotificationManager.class);
      notifications.createNotificationChannel(
          new NotificationChannel("float", "悬浮 Card", NotificationManager.IMPORTANCE_LOW));
      PendingIntent back = PendingIntent.getActivity(
          this, 0, new Intent(this, Viewer.class), PendingIntent.FLAG_IMMUTABLE);
      PendingIntent close = PendingIntent.getService(this, 1,
          new Intent(this, Floating.class).setAction("close"), PendingIntent.FLAG_IMMUTABLE);
      startForeground(1,
          new Notification.Builder(this, "float")
              .setSmallIcon(R.drawable.notification)
              .setContentTitle("RuneCard 正在悬浮")
              .setContentText("轻触翻转，双指缩放")
              .setContentIntent(back)
              .addAction(new Notification.Action.Builder(null, "收回", close).build())
              .setOngoing(true)
              .build());
      if (!Settings.canDrawOverlays(this) || Foil.current == null) {
        stopSelf();
        return START_NOT_STICKY;
      }
      wm = getSystemService(WindowManager.class);
      d = getResources().getDisplayMetrics().density;
      lp = new WindowManager.LayoutParams(WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
          WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
              | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
          PixelFormat.TRANSLUCENT);
      lp.gravity = Gravity.CENTER;
      if (Build.VERSION.SDK_INT >= 30) {
        lp.setFitInsetsTypes(0);
        lp.layoutInDisplayCutoutMode =
            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
      }
      lp.flags |= WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED;
      lp.setTitle("Rune floating card");
      panel = new Panel();
      resize(245 * d);

      wm.addView(panel, lp);
      active = this;
      Foil.attach(panel, true);
      panel.setScaleX(.68f);
      panel.setScaleY(.68f);
      panel.setAlpha(0f);
      panel.animate().alpha(1).scaleX(1).scaleY(1).setDuration(280).start();
      if (Foil.main != null)
        Foil.main.invalidate();
    } catch (RuntimeException ex) {
      Toast.makeText(this, "无法开启悬浮窗，请检查系统权限", Toast.LENGTH_LONG).show();
      stopSelf();
    }
    return START_NOT_STICKY;
  }
  int screenW() {
    return getResources().getDisplayMetrics().widthPixels;
  }
  int screenH() {
    return getResources().getDisplayMetrics().heightPixels;
  }
  void resize(float width) {
    lp.width =
        (int) Math.min(Math.min(screenW(), (screenH() - 60 * d) * .75f), Math.max(190 * d, width));
    lp.height = lp.width * 4 / 3;
    lp.x = lp.y = 0;
    if (panel.isAttachedToWindow())
      wm.updateViewLayout(panel, lp);
  }
  @Override
  public void onConfigurationChanged(android.content.res.Configuration c) {
    super.onConfigurationChanged(c);
    if (active == this)
      resize(lp.width);
  }
  @Override
  public void onDestroy() {
    pending = false;
    active = null;
    if (panel != null) {
      if (panel.isAttachedToWindow())
        wm.removeViewImmediate(panel);
      Foil.detach(panel);
    }
    if (Foil.main != null)
      Foil.main.invalidate();
    Foil.releaseIfUnused();
    stopForeground(true);
    super.onDestroy();
  }
  class Panel extends Gpu.Host {
    Paint p = new Paint(3);
    RectF face = new RectF();
    int mode;
    float x, y;
    boolean moved;
    ScaleGestureDetector scale;
    Panel() {
      super(Floating.this);
      scale = new ScaleGestureDetector(
          getContext(), new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override
            public boolean onScale(ScaleGestureDetector g) {
              resize(lp.width * g.getScaleFactor());
              return true;
            }
          });
      scale.setQuickScaleEnabled(false);
    }
    @Override
    protected void onDraw(Canvas c) {
      float w = getWidth(), cx = w / 2, cy = getHeight() * .5f;
      face.set(cx - w * .39f, cy - w * .52f, cx + w * .39f, cy + w * .52f);
      place(cx, cy, w * .78f, true);
      Foil.paint(c, face, p);
    }
    @Override
    protected void dispatchDraw(Canvas c) {
      super.dispatchDraw(c);
      float cx = getWidth() / 2f, bar = getHeight() - 16 * d;
      p.setColor(0xc8111111);
      c.drawCircle(cx, bar, 10 * d, p);
      p.setColor(0xffffffff);
      p.setStrokeWidth(1.35f * d);
      p.setStrokeCap(Paint.Cap.ROUND);
      float r = 3.15f * d;
      c.drawLine(cx - r, bar - r, cx + r, bar + r, p);
      c.drawLine(cx - r, bar + r, cx + r, bar - r, p);
    }
    @Override
    public boolean onTouchEvent(MotionEvent e) {
      float a = e.getX(), b = e.getY();
      scale.onTouchEvent(e);
      switch (e.getActionMasked()) {
        case MotionEvent.ACTION_DOWN:
          x = e.getRawX();
          y = e.getRawY();

          moved = false;
          mode = Math.abs(a - getWidth() / 2f) <= 23 * d && b >= getHeight() - 37 * d ? 3 : 1;
          if (mode == 1)
            Foil.pointer(1, a, b, face);
          break;
        case MotionEvent.ACTION_POINTER_DOWN:
          if (mode == 1)
            Foil.pointer(3, a, b, face);
          mode = 0;
          break;
        case MotionEvent.ACTION_MOVE:
          float dx = e.getRawX() - x, dy = e.getRawY() - y;
          moved |= Math.hypot(dx, dy) > 6 * d;
          if (mode == 1 && moved)
            Foil.pointer(0, a, b, face);
          break;
        case MotionEvent.ACTION_UP:
          if (mode == 3 && !moved)
            stopSelf();
          if (mode == 1) {
            Foil.pointer(2, a, b, face);
            if (!moved)
              Foil.input(4, 0, 0);
          }
        case MotionEvent.ACTION_CANCEL:
          if (mode == 1)
            Foil.pointer(3, a, b, face);
          mode = 0;
          break;
      }
      return true;
    }
  }
}
