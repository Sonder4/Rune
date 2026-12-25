@file:Suppress("DEPRECATION")

package art.rune.vault

import android.content.Context
import android.graphics.*
import android.hardware.Camera
import android.net.Uri
import android.view.*
import com.google.zxing.*
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executors

private fun qr(src: LuminanceSource): String? {
    val hints = mapOf(DecodeHintType.TRY_HARDER to true)
    for (s in listOf(src, src.invert())) {
        try {
            return QRCodeReader().decode(BinaryBitmap(HybridBinarizer(s)), hints).text
        } catch (_: ReaderException) {}
    }
    return null
}

fun photo(ctx: Context, uri: Uri): String {
    val src = ImageDecoder.createSource(ctx.contentResolver, uri)
    val bm =
        ImageDecoder.decodeBitmap(src) { d, info, _ ->
            d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            d.setTargetSampleSize(
                ((maxOf(info.size.width, info.size.height) + 1599) / 1600).coerceAtLeast(1)
            )
        }
    val w = bm.width
    val h = bm.height
    val pixels = IntArray(w * h)
    bm.getPixels(pixels, 0, w, 0, 0, w, h)
    bm.recycle()
    return try {
        requireNotNull(qr(RGBLuminanceSource(w, h, pixels)))
    } finally {
        pixels.fill(0)
    }
}

// The preview never leaves this process. Decode only one frame at a time.
class Lens(ctx: Context, val found: (String?) -> Unit) : SurfaceView(ctx), SurfaceHolder.Callback {
    private var cam: Camera? = null
    private val queue = Executors.newSingleThreadExecutor()

    init {
        holder.addCallback(this)
        setSecure(true)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        try {
            val camera = Camera.open()
            cam = camera
            val p = camera.parameters
            val size =
                p.supportedPreviewSizes.minByOrNull {
                    kotlin.math.abs(it.width - 1280) + kotlin.math.abs(it.height - 720)
                }!!
            p.setPreviewSize(size.width, size.height)
            p.previewFormat = ImageFormat.NV21
            if (Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE in p.supportedFocusModes)
                p.focusMode = Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE
            camera.parameters = p
            camera.setDisplayOrientation(90)
            camera.setPreviewDisplay(holder)
            camera.startPreview()
            frame(camera, size.width, size.height)
        } catch (e: Exception) {
            post { if (isAttachedToWindow) found(null) }
        }
    }

    private fun frame(c: Camera, w: Int, h: Int) {
        if (c !== cam) return
        c.setOneShotPreviewCallback { data, _ ->
            if (cam === c && data != null)
                queue.execute {
                    val qr =
                        runCatching { qr(PlanarYUVLuminanceSource(data, w, h, 0, 0, w, h, false)) }
                            .getOrNull()
                    postDelayed(
                        {
                            if (cam === c) {
                                if (qr != null) found(qr) else frame(c, w, h)
                            }
                        },
                        125,
                    )
                }
        }
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        cam?.release()
        cam = null
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        queue.shutdown()
    }
}
