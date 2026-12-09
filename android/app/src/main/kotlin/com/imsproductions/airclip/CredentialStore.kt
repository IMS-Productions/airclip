package com.imsproductions.airclip

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The pairing credential, encrypted with a Keystore key that never leaves this device. The file
 * is in the no-backup directory, and is useless without the key anyway.
 */
class CredentialStore(context: Context) {
	class Failure(cause: Exception) : Exception("The Android Keystore could not be used: ${cause.message}", cause)

	private val file = AtomicFile(File(context.noBackupFilesDir, "pairing"))

	/** Returns null only when nothing is saved, so an unreadable credential is not taken for a new device. */
	fun load(): String? {
		if (!file.baseFile.exists()) {
			return null
		}
		return keystore {
			val key = existingKey() ?: error("the key is missing")
			val sealed = file.readFully()
			val cipher = Cipher.getInstance(TRANSFORMATION)
			cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, IV_BYTES))
			String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES), Charsets.UTF_8)
		}
	}

	fun save(credential: String) {
		keystore {
			val cipher = Cipher.getInstance(TRANSFORMATION)
			cipher.init(Cipher.ENCRYPT_MODE, existingKey() ?: newKey())
			val sealed = cipher.iv + cipher.doFinal(credential.toByteArray(Charsets.UTF_8))
			val stream = file.startWrite()
			try {
				stream.write(sealed)
				file.finishWrite(stream)
			} catch (error: Exception) {
				file.failWrite(stream)
				throw error
			}
		}
	}

	fun delete() {
		keystore {
			file.delete()
			androidKeyStore().deleteEntry(ALIAS)
		}
	}

	private fun <T> keystore(action: () -> T): T = try {
		action()
	} catch (error: Exception) {
		throw Failure(error)
	}

	private fun androidKeyStore() = KeyStore.getInstance(PROVIDER).apply { load(null) }

	private fun existingKey() = androidKeyStore().getKey(ALIAS, null) as SecretKey?

	private fun newKey(): SecretKey {
		val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
		generator.init(
			KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
				.setBlockModes(KeyProperties.BLOCK_MODE_GCM)
				.setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
				.setKeySize(256)
				.build(),
		)
		return generator.generateKey()
	}

	private companion object {
		const val PROVIDER = "AndroidKeyStore"
		const val ALIAS = "pairing"
		const val TRANSFORMATION = "AES/GCM/NoPadding"
		const val IV_BYTES = 12
	}
}
