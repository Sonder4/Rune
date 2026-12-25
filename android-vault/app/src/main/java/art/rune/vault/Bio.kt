package art.rune.vault

import android.app.Activity
import android.hardware.biometrics.BiometricPrompt
import android.os.*
import android.security.keystore.*
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import javax.crypto.*
import javax.crypto.spec.GCMParameterSpec

class Bio(private val host: Activity) {
    private val alias = "rune.unlock.v1"
    private val wrap = AtomicFile(File(host.noBackupFilesDir, "quick"))
    private val store
        get() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private var signal: CancellationSignal? = null

    fun available() = wrap.baseFile.exists()

    fun disable() {
        wrap.delete()
        runCatching { store.deleteEntry(alias) }
    }

    fun cancel() {
        signal?.cancel()
        signal = null
    }

    fun start(setup: String?, onError: () -> Unit, success: (String?) -> Unit) {
        val cancellation = CancellationSignal()
        signal = cancellation
        try {
            if (setup != null) {
                val k = KeyGenerator.getInstance("AES", "AndroidKeyStore")
                val spec =
                    KeyGenParameterSpec.Builder(
                            alias,
                            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                        )
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setKeySize(256)
                        .setUserAuthenticationRequired(true)
                        .setInvalidatedByBiometricEnrollment(true)
                if (Build.VERSION.SDK_INT >= 30)
                    spec.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                k.init(spec.build())
                k.generateKey()
            }
            val key = store.getKey(alias, null) as SecretKey
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            val input =
                if (setup != null) {
                    cipher.init(Cipher.ENCRYPT_MODE, key)
                    setup.toByteArray()
                } else {
                    val bytes = wrap.readFully()
                    cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes, 0, 12))
                    bytes.copyOfRange(12, bytes.size)
                }
            val builder =
                BiometricPrompt.Builder(host)
                    .setTitle(if (setup != null) "启用生物识别" else "解锁 Rune 保险库")
                    .setNegativeButton("取消", host.mainExecutor) { _, _ -> input.fill(0) }
            if (Build.VERSION.SDK_INT >= 30)
                builder.setAllowedAuthenticators(KeyProperties.AUTH_BIOMETRIC_STRONG)
            builder
                .build()
                .authenticate(
                    BiometricPrompt.CryptoObject(cipher),
                    cancellation,
                    host.mainExecutor,
                    object : BiometricPrompt.AuthenticationCallback() {
                        override fun onAuthenticationError(code: Int, msg: CharSequence) {
                            input.fill(0)
                            if (!cancellation.isCanceled) onError()
                        }

                        override fun onAuthenticationSucceeded(
                            result: BiometricPrompt.AuthenticationResult
                        ) {
                            try {
                                if (cancellation.isCanceled) return
                                val c = result.cryptoObject!!.cipher!!
                                val output = c.doFinal(input)
                                try {
                                    if (setup != null) {
                                        require(c.iv.size == 12)
                                        val stream = wrap.startWrite()
                                        try {
                                            stream.write(c.iv + output)
                                            wrap.finishWrite(stream)
                                        } catch (e: Exception) {
                                            wrap.failWrite(stream)
                                            throw e
                                        }
                                        success(null)
                                    } else success(String(output, Charsets.UTF_8))
                                } finally {
                                    output.fill(0)
                                }
                            } catch (e: Exception) {
                                onError()
                            } finally {
                                input.fill(0)
                            }
                        }
                    },
                )
        } catch (e: Exception) {
            onError()
        }
    }
}
