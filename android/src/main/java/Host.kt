package dev.omp.lan

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.util.Base64
import java.util.UUID
import javax.crypto.*
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.*

fun invitation(link: String): Pair<String, String?> {
    val url = link.trim().toHttpUrl()
    require(
        url.isHttps &&
            url.username.isEmpty() &&
            url.password.isEmpty() &&
            url.encodedPath == "/" &&
            url.query == null
    )
    val challenge =
        url.fragment?.let {
            require(it.startsWith("pair=") && it.length > 5)
            it.removePrefix("pair=")
        }
    return url.newBuilder().fragment(null).build().toString().trimEnd('/') to challenge
}

fun id() = UUID.randomUUID().toString()

fun obj(vararg fields: Pair<String, Any?>) =
    JSONObject().apply { fields.forEach { put(it.first, it.second) } }

fun JSONObject.s(key: String) = if (isNull(key)) "" else optString(key)

fun JSONObject.rows(key: String = "items"): List<JSONObject> {
    val array = optJSONArray(key) ?: return emptyList()
    return (0 until array.length()).map { array.optJSONObject(it) ?: obj("label" to array.get(it)) }
}

class Failure(val status: Int, message: String) : Exception(message)

class Vault(context: Context) {
    private val prefs = context.getSharedPreferences("device", 0)
    private val key by lazy {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        store.getKey("lease", null)
            ?: KeyGenerator.getInstance("AES", "AndroidKeyStore")
                .apply {
                    init(
                        KeyGenParameterSpec.Builder(
                                "lease",
                                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                            )
                            .setBlockModes("GCM")
                            .setEncryptionPaddings("NoPadding")
                            .build()
                    )
                }
                .generateKey()
    }

    private fun cipher() = Cipher.getInstance("AES/GCM/NoPadding")

    fun read(): JSONObject =
        runCatching {
                val bytes = Base64.getDecoder().decode(prefs.getString("state", ""))
                val c = cipher()
                c.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes, 0, 12))
                JSONObject(String(c.doFinal(bytes, 12, bytes.size - 12)))
            }
            .getOrDefault(obj())

    fun save(state: JSONObject) {
        val c = cipher()
        c.init(Cipher.ENCRYPT_MODE, key)
        val encrypted = c.iv + c.doFinal(state.toString().toByteArray())
        check(
            prefs.edit().putString("state", Base64.getEncoder().encodeToString(encrypted)).commit()
        )
    }

    fun clear() {
        prefs.edit().clear().commit()
    }
}

class Host(val origin: String, var cookie: String = "") {
    private val client =
        OkHttpClient.Builder()
            .followRedirects(false)
            .retryOnConnectionFailure(false)
            .readTimeout(90, java.util.concurrent.TimeUnit.SECONDS)
            .build()

    private val reader = client.newBuilder().retryOnConnectionFailure(true).build()

    suspend fun call(
        path: String,
        body: JSONObject? = null,
        method: String = if (body == null) "GET" else "POST",
    ): JSONObject {
        val request =
            Request.Builder()
                .url("$origin/v1/$path")
                .header("Origin", origin)
                .header("Cookie", cookie)
                .method(method, body?.toString()?.toRequestBody("application/json".toMediaType()))
                .build()
        return withContext(Dispatchers.IO) {
            val transport = if (method == "GET") reader else client
            transport.newCall(request).execute().use { response ->
                val raw = response.body?.string().orEmpty()
                if (!response.isSuccessful)
                    throw Failure(
                        response.code,
                        runCatching { JSONObject(raw).getString("error") }
                            .getOrDefault("Host HTTP ${response.code}"),
                    )
                if (path.startsWith("remote/pairing")) {
                    response
                        .headers("Set-Cookie")
                        .map { it.substringBefore(';') }
                        .firstOrNull { it.startsWith("__Host-omp-") && !it.endsWith("=") }
                        ?.let { cookie = it }
                }
                when {
                    raw.startsWith("[") -> obj("items" to JSONArray(raw))
                    raw.isBlank() -> obj()
                    else -> JSONObject(raw)
                }
            }
        }
    }
}
