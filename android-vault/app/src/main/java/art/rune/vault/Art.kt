package art.rune.vault

import android.content.Context
import android.graphics.*
import android.view.View
import kotlin.math.*

const val ink = 0xff1a1a1a.toInt()
const val muted = 0xff6b6b6b.toInt()
const val lineColor = 0xffe8e8e8.toInt()
const val track = 0xffefefef.toInt()
const val panel = 0xfff7f7f7.toInt()
const val primaryInk = 0xff111111.toInt()

// The desktop viewer's corner marks around a simple line icon.
class Emblem(context: Context, private val symbol: String) : View(context) {
    private val icon = Glyph(context, symbol, ink)
    private val paint =
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xffbcbcbc.toInt()
            style = Paint.Style.STROKE
            strokeWidth = 1.4f
        }

    override fun onDraw(canvas: Canvas) {
        val scale = minOf(width / 124f, height / 138f)
        canvas.save()
        canvas.translate(width / 2f, height / 2f)
        canvas.scale(scale, scale)
        repeat(4) {
            canvas.drawPath(
                Path().apply {
                    moveTo(-43f, -29f)
                    lineTo(-43f, -37f)
                    quadTo(-43f, -43f, -37f, -43f)
                    lineTo(-29f, -43f)
                },
                paint,
            )
            canvas.rotate(90f)
        }
        icon.layout(0, 0, 44, 44)
        canvas.translate(-22f, -22f)
        icon.draw(canvas)
        canvas.restore()
    }
}

class Glyph(ctx: Context, val type: String, var tint: Int) : View(ctx) {
    var part = 1f

    override fun onDraw(c: Canvas) {
        val p =
            Paint(3).apply {
                color = tint
                style = Paint.Style.STROKE
                strokeWidth = 1.7f
                strokeCap = Paint.Cap.ROUND
                strokeJoin = Paint.Join.ROUND
            }
        c.scale(width / 24f, height / 24f)
        fun box(x: Float, y: Float, w: Float, h: Float, r: Float = 3f) =
            c.drawRoundRect(x, y, x + w, y + h, r, r, p)
        fun line(x: Int, y: Int, u: Int, v: Int) =
            c.drawLine(x.toFloat(), y.toFloat(), u.toFloat(), v.toFloat(), p)
        when (type) {
            "vault" -> {
                box(2f, 3f, 20f, 18f, 4f)
                c.drawCircle(11f, 12f, 4f, p)
                line(18, 10, 18, 14)
            }
            "clock" -> {
                c.drawCircle(12f, 13f, 8.5f, p)
                line(12, 9, 12, 13)
                line(12, 13, 16, 15)
                line(9, 1, 15, 1)
            }
            "settings" -> {
                for (i in 0..2) {
                    val x = if (i == 1) 15 else 8
                    val y = 5 + i * 7
                    line(2, y, x - 3, y)
                    line(x + 3, y, 22, y)
                    c.drawCircle(x.toFloat(), y.toFloat(), 2.3f, p)
                }
            }
            "lock" -> {
                box(4f, 10f, 16f, 12f)
                c.drawArc(7f, 2f, 17f, 17f, 180f, 180f, false, p)
                line(12, 15, 12, 17)
            }
            "search" -> {
                c.drawCircle(10f, 10f, 7f, p)
                line(16, 16, 21, 21)
            }
            "plus" -> {
                line(4, 12, 20, 12)
                line(12, 4, 12, 20)
            }
            "back" -> {
                line(4, 12, 21, 12)
                line(4, 12, 11, 5)
                line(4, 12, 11, 19)
            }
            "copy" -> {
                box(8f, 8f, 13f, 14f)
                c.drawPath(
                    Path().apply {
                        moveTo(4f, 16f)
                        lineTo(3f, 16f)
                        lineTo(3f, 3f)
                        lineTo(15f, 3f)
                        lineTo(15f, 5f)
                    },
                    p,
                )
            }
            "ring" -> {
                p.color = track
                c.drawCircle(12f, 12f, 10f, p)
                p.color = tint
                c.drawArc(2f, 2f, 22f, 22f, -90f, part * 360, false, p)
            }
            "scan" -> {
                repeat(4) {
                    line(3, 8, 3, 3)
                    line(3, 3, 8, 3)
                    c.rotate(90f, 12f, 12f)
                }
                line(5, 12, 19, 12)
            }
        }
    }
}
