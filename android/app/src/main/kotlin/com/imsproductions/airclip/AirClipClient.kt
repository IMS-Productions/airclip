package com.imsproductions.airclip

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** One history row, in the order the core lists them. */
data class Entry(
	val id: String,
	val name: String?,
	/** Missing while the entry is locked. */
	val preview: String?,
	/** Seconds since 1970. */
	val addedAt: Long?,
	val device: String?,
	/** Added here and not yet echoed by the server. */
	val local: Boolean,
) {
	val isLocked get() = preview == null
}

/** The server to talk to: one that was typed in, or the one a saved credential belongs to. */
sealed interface Server {
	data class Entered(val host: String, val port: String) : Server
	data class Saved(val credential: String) : Server

	fun toJson(): JSONObject = when (this) {
		is Entered -> JSONObject().put("host", host).put("port", port)
		is Saved -> JSONObject().put("credential", credential)
	}
}

data class ServerInfo(val url: String, val passwordSet: Boolean)

enum class PairMethod(val wire: String) {
	Code("code"),
	Password("password"),
	NewPassword("new_password"),
}

data class SyncReport(
	val status: Status,
	val reason: String?,
	/** Changes whenever stored history does. */
	val revision: Long,
	/** Changes not yet accepted by the server. */
	val pending: Int,
	/** News, each reported once. */
	val added: Boolean,
	val deleted: Boolean,
	val paired: List<String>,
) {
	enum class Status { Connecting, Replaying, Ready, Offline, Unauthorized, StreamChanged, Failed, Stopped }
}

data class PairingCode(val code: String, val expiresIn: Long)

class CoreException(val kind: Kind, message: String) : Exception(message) {
	enum class Kind {
		AlreadySetUp,
		NotSetUp,
		/** The master password is needed. */
		SignIn,
		Other,
	}
}

/** Owns the Rust client for the life of the process. The requests are listed in crates/airclip-ios/src/request.rs. */
class AirClipClient {
	private val handle = Bridge.create()

	suspend fun checkServer(server: Server): ServerInfo {
		val reply = send(request("check_server").put("server", server.toJson())) as JSONObject
		return ServerInfo(reply.getString("url"), reply.getBoolean("password_set"))
	}

	/** Returns a credential, which only the core reads. */
	suspend fun pair(server: Server, method: PairMethod, secret: String, deviceName: String): String =
		send(
			request("pair")
				.put("server", server.toJson())
				.put("method", method.wire)
				.put("secret", secret)
				.put("device_name", deviceName),
		) as String

	suspend fun open(directory: File, credential: String, fresh: Boolean, repaired: Boolean) {
		send(
			request("open")
				.put("directory", directory.path)
				.put("credential", credential)
				.put("fresh", fresh)
				.put("repaired", repaired),
		)
	}

	suspend fun start() {
		send(request("start"))
	}

	/** Returns once the sync worker has finished. */
	suspend fun stop() {
		send(request("stop"))
	}

	suspend fun poll(): SyncReport {
		val reply = send(request("poll")) as JSONObject
		val paired = reply.getJSONArray("paired")
		return SyncReport(
			status = status(reply.getString("status")),
			reason = reply.optStringOrNull("reason"),
			revision = reply.getLong("revision"),
			pending = reply.getInt("pending"),
			added = reply.getBoolean("added"),
			deleted = reply.getBoolean("deleted"),
			paired = List(paired.length()) { paired.getString(it) },
		)
	}

	suspend fun history(): List<Entry> {
		val rows = send(request("history")) as JSONArray
		return List(rows.length()) { index ->
			val row = rows.getJSONObject(index)
			Entry(
				id = row.getString("id"),
				name = row.optStringOrNull("name"),
				preview = row.optStringOrNull("preview"),
				addedAt = if (row.isNull("added_at")) null else row.getLong("added_at"),
				device = row.optStringOrNull("device"),
				local = row.optBoolean("local"),
			)
		}
	}

	suspend fun text(id: String, password: String): String =
		send(request("text").put("id", id).put("password", password)) as String

	suspend fun capture(text: String) {
		send(request("capture").put("text", text))
	}

	suspend fun delete(id: String) {
		send(request("delete").put("id", id))
	}

	suspend fun rename(id: String, name: String) {
		send(request("rename").put("id", id).put("name", name))
	}

	suspend fun lock(id: String, password: String) {
		send(request("lock").put("id", id).put("password", password))
	}

	/** Without a password, uses an earlier sign-in. */
	suspend fun pairingCode(password: String?, create: Boolean): PairingCode {
		val request = request("pairing_code").put("create", create)
		if (password != null) {
			request.put("password", password)
		}
		val reply = send(request) as JSONObject
		return PairingCode(reply.getString("code"), reply.getLong("expires_in"))
	}

	private fun request(op: String) = JSONObject().put("op", op)

	/** Core calls block on the network, disk or key derivation. */
	private suspend fun send(request: JSONObject): Any? = withContext(Dispatchers.IO) {
		val reply = Bridge.call(handle, request.toString())
			?: throw CoreException(CoreException.Kind.Other, "airclip did not reply.")
		val decoded = JSONObject(reply)
		decoded.optJSONObject("error")?.let { error ->
			throw CoreException(kind(error.getString("kind")), error.getString("message"))
		}
		decoded.opt("ok").takeUnless { it == JSONObject.NULL }
	}

	private fun kind(wire: String) = when (wire) {
		"already_set_up" -> CoreException.Kind.AlreadySetUp
		"not_set_up" -> CoreException.Kind.NotSetUp
		"sign_in" -> CoreException.Kind.SignIn
		else -> CoreException.Kind.Other
	}

	private fun status(wire: String) = when (wire) {
		"connecting" -> SyncReport.Status.Connecting
		"replaying" -> SyncReport.Status.Replaying
		"ready" -> SyncReport.Status.Ready
		"offline" -> SyncReport.Status.Offline
		"unauthorized" -> SyncReport.Status.Unauthorized
		"stream_changed" -> SyncReport.Status.StreamChanged
		"failed" -> SyncReport.Status.Failed
		else -> SyncReport.Status.Stopped
	}
}

private fun JSONObject.optStringOrNull(key: String): String? = if (isNull(key)) null else getString(key)
