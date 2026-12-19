package com.hyperdrive.mobile

import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.Collections

object NetworkAddresses {
    fun localIpv4(): List<String> = runCatching {
        NetworkInterface.getNetworkInterfaces()?.let { interfaces ->
            Collections.list(interfaces)
                .asSequence()
                .filter { it.isUp && !it.isLoopback }
                .flatMap { networkInterface ->
                    Collections.list(networkInterface.inetAddresses).asSequence()
                }
                .filterIsInstance<Inet4Address>()
                .filter { !it.isLoopbackAddress && it.isSiteLocalAddress }
                .mapNotNull { it.hostAddress }
                .distinct()
                .sorted()
                .toList()
        } ?: emptyList()
    }.getOrDefault(emptyList())
}
