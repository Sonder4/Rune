package art.rune.vault

import android.net.Uri
import android.util.AtomicFile
import app.keemobile.kotpass.cryptography.EncryptedValue
import app.keemobile.kotpass.database.*
import app.keemobile.kotpass.database.header.KdfParameters
import app.keemobile.kotpass.models.*
import java.io.*
import java.security.SecureRandom
import java.time.Instant
import java.util.UUID

typealias Book = KeePassDatabase.Ver4x

fun creds(s: String) = Credentials.from(EncryptedValue.fromString(s))

fun hidden(s: String) = EntryValue.Encrypted(EncryptedValue.fromString(s))

fun Entry.value(field: String) = fields[field]?.content.orEmpty()

val Entry.favorite
    get() = tags.contains("RuneFavorite")
val Entry.title
    get() = value("Title").ifBlank { "未命名" }

data class Row(val folder: Group, val entry: Entry)

fun Book.rows(): List<Row> = buildList {
    fun visit(g: Group) {
        g.entries.forEach { add(Row(g, it)) }
        g.groups.filter { it.uuid != content.meta.recycleBinUuid }.forEach(::visit)
    }
    visit(content.group)
}

fun Book.withEntry(old: Row?, entry: Entry?, groupName: String): Book {
    val root = content.group
    val target =
        when {
            old != null && groupName == old.folder.name -> old.folder.uuid
            groupName == root.name -> root.uuid
            else ->
                root.groups
                    .firstOrNull { it.name == groupName && it.uuid != content.meta.recycleBinUuid }
                    ?.uuid
        }
    val now = Instant.now()
    fun update(g: Group): Group {
        val entries = g.entries.filterNot { it.uuid == old?.entry?.uuid }.toMutableList()
        if (entry != null && g.uuid == target)
            entries.add(
                entry.copy(
                    times = (entry.times ?: TimeData.create()).copy(lastModificationTime = now)
                )
            )
        return g.copy(entries = entries, groups = g.groups.map(::update))
    }
    var changed = update(root)
    if (entry != null && target == null)
        changed =
            changed.copy(
                groups =
                    changed.groups + Group(UUID.randomUUID(), groupName, entries = listOf(entry))
            )
    val deleted =
        if (entry == null && old != null)
            content.deletedObjects + DeletedObject(old.entry.uuid, now)
        else content.deletedObjects
    return copy(content = content.copy(group = changed, deletedObjects = deleted))
}

object Codes {
    init {
        System.loadLibrary("runeotp")
    }

    external fun token(uri: String, ts: Long): String?

    fun normalized(raw: String, title: String, user: String): String {
        val text = raw.trim()
        if (text.isEmpty()) return ""
        if (text.startsWith("otpauth://")) return text
        val base = text.uppercase().filterNot { it.isWhitespace() }.trimEnd('=')
        require(base.matches(Regex("[A-Z2-7]+")))
        val issuer = Uri.encode(title.replace(':', ' '))
        return "otpauth://totp/$issuer:" +
            Uri.encode(user.replace(':', ' ').ifBlank { "Rune" }) +
            "?secret=$base&issuer=$issuer"
    }

    fun valid(u: String): Boolean =
        runCatching {
                val uri = Uri.parse(u)
                u.length <= 4096 &&
                    u.startsWith("otpauth://totp/") &&
                    listOf("period", "secret", "digits", "algorithm").all {
                        uri.getQueryParameters(it).size <= 1
                    } &&
                    token(u, 59) != null
            }
            .getOrDefault(false)
}

private val rng = SecureRandom()

fun generate(length: Int, symbols: Boolean): String {
    val sets = mutableListOf("ABCDEFGHJKLMNPQRSTUVWXYZ", "abcdefghijkmnopqrstuvwxyz", "23456789")
    if (symbols) sets.add("!@#$%&*+-_=?")
    val all = sets.joinToString("")
    fun pick(s: String) = s[rng.nextInt(s.length)]
    return (sets.map(::pick) + List(length - sets.size) { pick(all) })
        .shuffled(rng)
        .joinToString("")
}

class Store(dir: File) {
    private val saved = AtomicFile(File(dir, "vault.kdbx"))

    fun exists() = saved.baseFile.exists()

    fun bytes() = saved.readFully()

    fun read(raw: ByteArray, c: Credentials): Book {
        require(raw.size in 12..MAX && raw[10].toInt() == 4)
        return KeePassDatabase.decode(raw.inputStream(), c) as Book
    }

    fun new(p: String): Book {
        check(!exists())
        val db = Book.create("个人", Meta(name = "Rune"), creds(p))
        val k =
            (db.header.kdfParameters as KdfParameters.Argon2).copy(
                variant = KdfParameters.Argon2.Variant.Argon2id,
                iterations = 3UL,
            )
        return save(db.copy(header = db.header.copy(kdfParameters = k)))
    }

    fun save(db: Book): Book {
        val raw = ByteArrayOutputStream().also { db.encode(it) }.toByteArray()
        val checked = read(raw, db.credentials)
        require(checked.rows().size == db.rows().size)
        commit(raw)
        return checked
    }

    fun restore(raw: ByteArray, p: String): Book {
        check(!exists())
        val verified = read(raw, creds(p))
        commit(raw)
        return verified
    }

    private fun commit(raw: ByteArray) {
        val out = saved.startWrite()
        try {
            out.write(raw)
            out.fd.sync()
            saved.finishWrite(out)
        } catch (e: Exception) {
            saved.failWrite(out)
            throw e
        }
        check(saved.readFully().contentEquals(raw))
    }

    companion object {
        const val MAX = 16 * 1024 * 1024
    }
}
