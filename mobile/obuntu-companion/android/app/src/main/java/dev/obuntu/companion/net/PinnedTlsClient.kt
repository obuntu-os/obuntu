package dev.obuntu.companion.net

import dev.obuntu.companion.crypto.ObuntuCrypto
import okhttp3.ConnectionSpec
import okhttp3.OkHttpClient
import java.net.InetAddress
import java.net.URI
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.security.interfaces.ECPublicKey
import java.util.Base64
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager

/**
 * TLS pinning criteria for an Obuntu host.
 * Directly pins the laptop's leaf certificate SHA-256, SPKI SHA-256, or P-256 identity key
 * so Android users never need to import a manual CA certificate.
 */
data class TlsPinSpec(
    val expectedCertSha256Hex: String? = null,
    val expectedSpkiPin: String? = null,
    val expectedIdentityPubRaw: ByteArray? = null,
    val expectedIdentityFingerprint: String? = null
)

object PinnedTlsClient {
    /**
     * Ensures the target URL is HTTPS on a private LAN / Tailscale / `.ts.net` address.
     * Prevents accidental leakage of pairing tokens or signed requests to public endpoints.
     */
    fun isPrivateOrTailscaleUrl(baseUrl: String): Boolean {
        val uri = runCatching { URI(baseUrl) }.getOrNull() ?: return false
        if (uri.scheme?.lowercase() != "https") return false
        val host = uri.host?.trim('[', ']')?.lowercase() ?: return false
        if (host.endsWith(".ts.net")) return true
        val addr = runCatching { InetAddress.getByName(host) }.getOrNull() ?: return false
        if (addr.isSiteLocalAddress || addr.isLinkLocalAddress || addr.isLoopbackAddress) return true
        val b = addr.address
        // Tailscale / RFC 6598 CGNAT 100.64.0.0/10
        if (b.size == 4 && (b[0].toInt() and 0xff) == 100 && (b[1].toInt() and 0xc0) == 64) return true
        // IPv6 Unique Local fc00::/7
        if (b.size == 16 && (b[0].toInt() and 0xfe) == 0xfc) return true
        return false
    }

    fun build(pin: TlsPinSpec, forSse: Boolean = false): OkHttpClient {
        val systemTrustManager = loadSystemTrustManager()
        val trustManager = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                throw CertificateException("Client auth not used")
            }

            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                val leaf = chain?.firstOrNull()
                    ?: throw CertificateException("Empty server certificate chain")
                leaf.checkValidity()
                if (matchesPin(leaf, pin)) {
                    return
                }
                // Fallback for Tailscale Let's Encrypt certs when leaf uses a separate TLS key:
                // require full system CA chain validation (application-layer X-Srv-Sig still enforces identity key).
                systemTrustManager.checkServerTrusted(chain, authType)
            }

            override fun getAcceptedIssuers(): Array<X509Certificate> =
                systemTrustManager.acceptedIssuers
        }

        val sslContext = SSLContext.getInstance("TLSv1.3").apply {
            init(null, arrayOf(trustManager), SecureRandom())
        }

        return OkHttpClient.Builder()
            .connectionSpecs(listOf(ConnectionSpec.MODERN_TLS))
            .sslSocketFactory(sslContext.socketFactory, trustManager)
            .hostnameVerifier { hostname, session ->
                val peerCert = runCatching { session.peerCertificates.firstOrNull() as? X509Certificate }.getOrNull()
                    ?: return@hostnameVerifier false
                if (matchesPin(peerCert, pin)) {
                    true
                } else {
                    javax.net.ssl.HttpsURLConnection.getDefaultHostnameVerifier().verify(hostname, session)
                }
            }
            .connectTimeout(10, TimeUnit.SECONDS)
            .writeTimeout(10, TimeUnit.SECONDS)
            .readTimeout(if (forSse) 0L else 30L, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)
            .build()
    }

    internal fun matchesPin(leaf: X509Certificate, pin: TlsPinSpec): Boolean {
        val certSha256 = ObuntuCrypto.hexLower(ObuntuCrypto.sha256(leaf.encoded))
        if (!pin.expectedCertSha256Hex.isNullOrBlank() &&
            certSha256.equals(pin.expectedCertSha256Hex.trim(), ignoreCase = true)
        ) {
            return true
        }
        val spkiDigest = ObuntuCrypto.sha256(leaf.publicKey.encoded)
        val spkiPinStd = "sha256/" + Base64.getEncoder().encodeToString(spkiDigest)
        val spkiB64u = ObuntuCrypto.b64u(spkiDigest)
        if (!pin.expectedSpkiPin.isNullOrBlank()) {
            val want = pin.expectedSpkiPin.trim()
            if (want == spkiPinStd || want == spkiB64u || want.equals(ObuntuCrypto.hexLower(spkiDigest), ignoreCase = true)) {
                return true
            }
        }
        if (leaf.publicKey is ECPublicKey) {
            val rawPub = runCatching { ObuntuCrypto.pubRaw(leaf.publicKey) }.getOrNull()
            if (rawPub != null) {
                if (pin.expectedIdentityPubRaw != null && rawPub.contentEquals(pin.expectedIdentityPubRaw)) {
                    return true
                }
                if (!pin.expectedIdentityFingerprint.isNullOrBlank() &&
                    ObuntuCrypto.fingerprint(rawPub) == pin.expectedIdentityFingerprint
                ) {
                    return true
                }
            }
        }
        return false
    }

    private fun loadSystemTrustManager(): X509TrustManager {
        val factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
        factory.init(null as java.security.KeyStore?)
        return factory.trustManagers.filterIsInstance<X509TrustManager>().first()
    }
}
