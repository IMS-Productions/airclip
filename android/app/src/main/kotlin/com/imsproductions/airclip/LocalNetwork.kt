package com.imsproductions.airclip

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.net.InetAddress

/**
 * From Android 17, reaching a server on the local network needs ACCESS_LOCAL_NETWORK. Without it,
 * connections there only time out, so the app asks before connecting rather than after.
 */
object LocalNetwork {
	const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

	fun isGranted(context: Context) =
		Build.VERSION.SDK_INT < 37 || context.checkSelfPermission(PERMISSION) == PackageManager.PERMISSION_GRANTED

	/** True when `host` is on the local network and the permission has not been granted. */
	suspend fun isNeeded(context: Context, host: String): Boolean {
		if (isGranted(context) || host.isBlank()) return false
		val name = host.trim().removeSurrounding("[", "]")
		if (name.endsWith(".local", ignoreCase = true)) return true
		// A name that does not resolve is not ours to report; the connection attempt says so.
		val addresses = withContext(Dispatchers.IO) {
			runCatching { InetAddress.getAllByName(name).toList() }.getOrDefault(emptyList())
		}
		return addresses.any(::isLocal)
	}

	/**
	 * Private IPv4 and link-local addresses. Not IPv6 unique local addresses: VPNs such as
	 * Tailscale use them, and Android does not block traffic through a VPN.
	 */
	private fun isLocal(address: InetAddress) = address.isSiteLocalAddress || address.isLinkLocalAddress
}
