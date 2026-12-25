package art.rune.vault

import android.content.Context
import android.graphics.*
import android.view.View
import kotlin.math.*

const val night = 0xff12101f.toInt()
const val panel = 0xff211e33.toInt()
const val raised = 0xff302a48.toInt()
const val lilac = 0xffceb9ff.toInt()
const val gold = 0xffffdca1.toInt()
const val white = 0xfffbf7ff.toInt()
const val muted = 0xffb7aecb.toInt()
const val danger = 0xffffa79f.toInt()
const val mint = 0xff85e2ca.toInt()

class Emblem(context: Context, val compact: Boolean = false) : View(context) {
    override fun onDraw(c: Canvas) {
        val s = minOf(width / 350f, height / 248f)
        c.translate(width / 2f, height / 2f)
        c.scale(s, s)
        val p = Paint(Paint.ANTI_ALIAS_FLAG)
        fun circle(r: Float, color: Int, stroke: Float = 0f) {
            p.style = if (stroke > 0) Paint.Style.STROKE else Paint.Style.FILL
            p.strokeWidth = stroke
            p.color = color
            c.drawCircle(0f, 0f, r, p)
        }
        fun star(x: Float, y: Float, r: Float) {
            p.style = Paint.Style.FILL
            p.color = gold
            c.drawPath(
                Path().apply {
                    moveTo(x, y - r)
                    quadTo(x, y, x + r * .68f, y)
                    quadTo(x, y, x, y + r)
                    quadTo(x, y, x - r * .68f, y)
                    quadTo(x, y, x, y - r)
                },
                p,
            )
        }
        p.shader = RadialGradient(0f, 0f, 166f, 0x966b44ce.toInt(), 0, Shader.TileMode.CLAMP)
        c.drawCircle(0f, 0f, 166f, p)
        p.shader = null
        val rand = java.util.Random(712)
        repeat(70) {
            p.color = 0x70fff6e3
            c.drawCircle(
                rand.nextFloat() * 340 - 170,
                rand.nextFloat() * 210 - 105,
                rand.nextFloat() * 1.1f + .24f,
                p,
            )
        }
        circle(105f, 0x48c4afff, 1f)
        circle(91f, 0x66c4afff, .7f)
        c.save()
        c.rotate(-24f)
        p.color = 0x88ffd8a9.toInt()
        c.drawOval(-153f, -47f, 153f, 47f, p)
        c.restore()
        repeat(60) {
            c.rotate(6f)
            p.color = if (it % 5 == 0) gold else 0x70c3afff
            c.drawLine(0f, -85f, 0f, if (it % 5 == 0) -77f else -82f, p)
        }
        p.shader =
            LinearGradient(
                -65f,
                -65f,
                50f,
                50f,
                intArrayOf(white, lilac, 0xff7154bc.toInt(), gold),
                null,
                Shader.TileMode.CLAMP,
            )
        circle(70f, white)
        p.shader = null
        circle(66f, night)
        p.shader =
            LinearGradient(
                -35f,
                -68f,
                38f,
                68f,
                0xff665295.toInt(),
                0xff211633.toInt(),
                Shader.TileMode.CLAMP,
            )
        circle(62f, white)
        p.shader = null
        circle(55f, 0x88dbc3ff.toInt(), .8f)
        p.style = Paint.Style.STROKE
        p.color = gold
        p.strokeWidth = 1.35f
        c.drawPath(
            Path().apply {
                moveTo(0f, -49f)
                lineTo(39f, 0f)
                lineTo(0f, 49f)
                lineTo(-39f, 0f)
                close()
            },
            p,
        )
        p.style = Paint.Style.FILL
        p.shader =
            LinearGradient(
                0f,
                -27f,
                0f,
                25f,
                0xfffff6d9.toInt(),
                0xffefb976.toInt(),
                Shader.TileMode.CLAMP,
            )
        c.drawCircle(0f, -9f, 12f, p)
        c.drawPath(
            Path().apply {
                moveTo(0f, -18f)
                lineTo(9f, 23f)
                lineTo(-9f, 23f)
                close()
            },
            p,
        )
        p.shader = null
        star(-97f, 30f, 14f)
        star(109f, -81f, 18f)
        star(128f, -57f, 6f)
        star(-63f, -85f, 7f)
        star(53f, 91f, 7f)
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
                p.color = raised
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
