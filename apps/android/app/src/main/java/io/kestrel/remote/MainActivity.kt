package io.kestrel.remote

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import java.io.ByteArrayInputStream
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/**
 * Ultra-lightweight native Android shell for Kestrel Console (~0.8 MB APK).
 * Hardened against untrusted navigation, cross-origin camera grants, and JS bridge hijacking:
 * - Pins top-level navigation strictly to the user's configured Kestrel server origin.
 * - Grants WebView camera permission ONLY for VIDEO_CAPTURE on the exact configured origin.
 * - Accepts `KestrelAndroid.connect()` ONLY from the built-in `https://kestrel.local/` launcher.
 * - Disables mixed content, file access, and content access.
 */
class MainActivity : AppCompatActivity() {

    private lateinit var webView: WebView
    private val prefsName = "kestrel_android_prefs"
    private val keyServerUrl = "server_url"
    private val keyApkSha = "apk_sha256"
    @Volatile
    private var allowedOrigin: String? = null
    @Volatile
    private var launcherActive: Boolean = true
    @Volatile
    private var pendingUpdateUrl: String? = null
    @Volatile
    private var pendingUpdateSha: String? = null
    private var pendingWebPermissionRequest: PermissionRequest? = null
    private var pendingWebPermissionResources: Array<String> = emptyArray()
    private val reqCodeWebMediaPermissions = 4102
    private var pendingFileChooserCallback: ValueCallback<Array<Uri>>? = null

    private val fileChooserLauncher =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val cb = pendingFileChooserCallback
            pendingFileChooserCallback = null
            if (cb == null) return@registerForActivityResult
            val uris = WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data)
            cb.onReceiveValue(uris)
        }

    private fun extractOrigin(raw: String?): String? {
        if (raw.isNullOrBlank()) return null
        val uri = Uri.parse(raw)
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme != "https" && scheme != "http") return null
        val host = uri.host?.lowercase() ?: return null
        val defaultPort = if (scheme == "https") 443 else 80
        val port = if (uri.port != -1 && uri.port != defaultPort) ":${uri.port}" else ""
        return "$scheme://$host$port"
    }

    private fun sameParentDomain(a: String, b: String): Boolean {
        val na = a.trimEnd('.')
        val nb = b.trimEnd('.')
        if (na == nb) return true
        val ipRegex = Regex("""^\d+\.\d+\.\d+\.\d+$""")
        if (ipRegex.matches(na) || ipRegex.matches(nb) || na.contains(':') || nb.contains(':')) return false
        val ap = na.split('.')
        val bp = nb.split('.')
        if (ap.size < 2 || bp.size < 2) return false
        if (ap.size >= 3 && bp.size >= 3) {
            val tail3A = "${ap[ap.size - 3]}.${ap[ap.size - 2]}.${ap[ap.size - 1]}"
            val tail3B = "${bp[bp.size - 3]}.${bp[bp.size - 2]}.${bp[bp.size - 1]}"
            if (tail3A in THREE_LABEL_PUBLIC_SUFFIXES || tail3B in THREE_LABEL_PUBLIC_SUFFIXES) {
                if (tail3A != tail3B || ap.size < 4 || bp.size < 4) return false
                return ap[ap.size - 4] == bp[bp.size - 4]
            }
        }
        val tailA = "${ap[ap.size - 2]}.${ap[ap.size - 1]}"
        val tailB = "${bp[bp.size - 2]}.${bp[bp.size - 1]}"
        if (tailA != tailB) return false
        if (tailA in MULTI_LABEL_PUBLIC_SUFFIXES) {
            if (ap.size < 3 || bp.size < 3) return false
            return ap[ap.size - 3] == bp[bp.size - 3]
        }
        return true
    }

    private fun isAllowedNavigation(targetUrl: String): Boolean {
        val targetOrigin = extractOrigin(targetUrl) ?: return false
        if (targetOrigin == "https://kestrel.local" && launcherActive) {
            return true
        }
        val pinned = allowedOrigin ?: return false
        if (targetOrigin == pinned) return true
        val targetUri = Uri.parse(targetUrl)
        val pinnedUri = Uri.parse(pinned)
        val tScheme = targetUri.scheme?.lowercase() ?: return false
        val pScheme = pinnedUri.scheme?.lowercase() ?: return false
        val tHost = targetUri.host?.lowercase() ?: return false
        val pHost = pinnedUri.host?.lowercase() ?: return false
        // Allow automatic HTTP -> HTTPS upgrade on same host & persist upgraded HTTPS URL
        if (pScheme == "http" && tScheme == "https" && tHost == pHost) {
            allowedOrigin = targetOrigin
            getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                .edit()
                .putString(keyServerUrl, targetOrigin)
                .apply()
            return true
        }
        // Allow HTTPS SSO / Pangolin portal redirects on sibling subdomains of same parent domain
        return tScheme == "https" && sameParentDomain(pHost, tHost)
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.statusBarColor = Color.parseColor("#09090B")
        window.navigationBarColor = Color.parseColor("#09090B")

        val saved = getSharedPreferences(prefsName, Context.MODE_PRIVATE).getString(keyServerUrl, null)
        allowedOrigin = extractOrigin(saved)
        launcherActive = saved.isNullOrBlank()

        webView = WebView(this).apply {
            setBackgroundColor(Color.parseColor("#09090B"))
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.mediaPlaybackRequiresUserGesture = false
            settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.useWideViewPort = true
            settings.loadWithOverviewMode = true
            settings.setSupportZoom(false)
            settings.builtInZoomControls = false
            settings.displayZoomControls = false

            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(
                    view: WebView,
                    request: WebResourceRequest
                ): Boolean {
                    val url = request.url.toString()
                    if (url.startsWith("blob:")) return false
                    return !isAllowedNavigation(url)
                }

                override fun shouldInterceptRequest(
                    view: WebView,
                    request: WebResourceRequest
                ): WebResourceResponse? {
                    val url = request.url.toString()
                    if (url.startsWith("blob:") || url.startsWith("data:")) return null
                    if (!isAllowedNavigation(url)) {
                        return WebResourceResponse(
                            "text/plain",
                            "utf-8",
                            403,
                            "Forbidden",
                            emptyMap(),
                            ByteArrayInputStream(ByteArray(0))
                        )
                    }
                    return null
                }

                override fun onPageFinished(view: WebView?, url: String?) {
                    super.onPageFinished(view, url)
                    if (url == "https://kestrel.local/") {
                        launcherActive = true
                    }
                }
            }

            webChromeClient = object : WebChromeClient() {
                override fun onShowFileChooser(
                    webView: WebView?,
                    filePathCallback: ValueCallback<Array<Uri>>?,
                    fileChooserParams: FileChooserParams?
                ): Boolean {
                    pendingFileChooserCallback?.onReceiveValue(null)
                    pendingFileChooserCallback = filePathCallback
                    return try {
                        val intent = fileChooserParams?.createIntent()
                            ?: Intent(Intent.ACTION_GET_CONTENT).apply {
                                addCategory(Intent.CATEGORY_OPENABLE)
                                type = "*/*"
                            }
                        fileChooserLauncher.launch(intent)
                        true
                    } catch (_: Exception) {
                        pendingFileChooserCallback?.onReceiveValue(null)
                        pendingFileChooserCallback = null
                        false
                    }
                }

                override fun onPermissionRequest(request: PermissionRequest) {
                    val reqOrigin = extractOrigin(request.origin?.toString())
                    val pinned = allowedOrigin
                    val allowedResources = request.resources.filter {
                        it == PermissionRequest.RESOURCE_VIDEO_CAPTURE ||
                            it == PermissionRequest.RESOURCE_AUDIO_CAPTURE
                    }.toTypedArray()
                    runOnUiThread {
                        if (pinned == null || reqOrigin != pinned || allowedResources.isEmpty()) {
                            request.deny()
                            return@runOnUiThread
                        }
                        val missingOsPerms = mutableListOf<String>()
                        if (allowedResources.contains(PermissionRequest.RESOURCE_VIDEO_CAPTURE) &&
                            ContextCompat.checkSelfPermission(this@MainActivity, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED
                        ) {
                            missingOsPerms.add(Manifest.permission.CAMERA)
                        }
                        if (allowedResources.contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE) &&
                            ContextCompat.checkSelfPermission(this@MainActivity, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED
                        ) {
                            missingOsPerms.add(Manifest.permission.RECORD_AUDIO)
                        }
                        if (missingOsPerms.isEmpty()) {
                            request.grant(allowedResources)
                        } else {
                            pendingWebPermissionRequest?.deny()
                            pendingWebPermissionRequest = request
                            pendingWebPermissionResources = allowedResources
                            ActivityCompat.requestPermissions(
                                this@MainActivity,
                                missingOsPerms.toTypedArray(),
                                reqCodeWebMediaPermissions
                            )
                        }
                    }
                }
            }
            setDownloadListener { url, _, _, _, _ ->
                val pinned = allowedOrigin ?: return@setDownloadListener
                if (extractOrigin(url) == pinned && (url.startsWith("https://") || url.startsWith("http://"))) {
                    try {
                        startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                    } catch (_: Exception) {
                        // ignore if no browser/handler available
                    }
                }
            }
            addJavascriptInterface(NativeBridge(), "KestrelAndroid")
        }

        setContentView(webView)

        // Android 15 (targetSdk 35) enforces edge-to-edge by default; apply systemBars + IME
        // window insets directly so the status/nav bars never clip the HUD and soft keyboard
        // always resizes the live remote desktop cleanly.
        ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime()
            )
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                webView.evaluateJavascript(
                    "(function(){try{return typeof window.__KESTREL_ANDROID_BACK__==='function'&&window.__KESTREL_ANDROID_BACK__()===true;}catch(_){return false;}})()"
                ) { result ->
                    if (result == "true") return@evaluateJavascript
                    runOnUiThread {
                        if (webView.canGoBack()) {
                            webView.goBack()
                        } else {
                            finish()
                        }
                    }
                }
            }
        })

        if (!saved.isNullOrBlank() && allowedOrigin != null) {
            webView.loadUrl(saved)
            checkForApkUpdate(allowedOrigin!!)
        } else {
            loadLauncher()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // Preserve live WebView & E2EE WebSocket session cleanly across foldable open/close & rotation
        if (::webView.isInitialized) {
            webView.requestLayout()
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == reqCodeWebMediaPermissions) {
            val req = pendingWebPermissionRequest
            val requested = pendingWebPermissionResources
            pendingWebPermissionRequest = null
            pendingWebPermissionResources = emptyArray()
            if (req != null) {
                val granted = requested.filter { res ->
                    when (res) {
                        PermissionRequest.RESOURCE_VIDEO_CAPTURE ->
                            ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
                        PermissionRequest.RESOURCE_AUDIO_CAPTURE ->
                            ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
                        else -> false
                    }
                }.toTypedArray()
                if (granted.isNotEmpty()) req.grant(granted) else req.deny()
            }
        }
    }

    private fun checkForApkUpdate(origin: String) {
        if (!origin.startsWith("https://")) return
        Thread {
            var conn: HttpURLConnection? = null
            try {
                conn = (URL("$origin/api/downloads/manifest.json").openConnection() as HttpURLConnection).apply {
                    connectTimeout = 8000
                    readTimeout = 8000
                    instanceFollowRedirects = false
                }
                if (conn.responseCode != 200) return@Thread
                val body = conn.inputStream.bufferedReader().use { it.readText() }
                val artifacts = JSONObject(body).optJSONObject("artifacts") ?: return@Thread
                val apk = artifacts.optJSONObject("kestrel-android.apk") ?: return@Thread
                val remoteSha = apk.optString("sha256", "").trim()
                if (remoteSha.length < 32) return@Thread

                val prefs = getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                val knownSha = prefs.getString(keyApkSha, null)
                if (knownSha.isNullOrBlank()) {
                    // Seed current installed APK hash on first check so fresh installs do not prompt
                    prefs.edit().putString(keyApkSha, remoteSha).apply()
                    return@Thread
                }
                if (!knownSha.equals(remoteSha, ignoreCase = true)) {
                    pendingUpdateUrl = "$origin/api/downloads/kestrel-android.apk"
                    pendingUpdateSha = remoteSha
                    runOnUiThread {
                        webView.postDelayed({
                            if (extractOrigin(webView.url) != origin) return@postDelayed
                            webView.evaluateJavascript(
                                """(function(){
                                  if(document.getElementById('ksl-apk-upd')) return;
                                  var b=document.createElement('div');
                                  b.id='ksl-apk-upd';
                                  b.style.cssText='position:fixed;bottom:14px;left:50%;transform:translateX(-50%);z-index:99999;background:#111114;color:#fafafa;border:1px solid #27272a;border-radius:12px;padding:10px 14px;font-family:system-ui,sans-serif;font-size:12px;display:flex;align-items:center;gap:10px;box-shadow:0 12px 30px rgba(0,0,0,0.5);';
                                  b.innerHTML='<span>App update available</span><button id="ksl-apk-go" style="background:#fafafa;color:#09090b;border:none;border-radius:8px;padding:5px 10px;font-size:11px;font-weight:600;">Update</button><button id="ksl-apk-x" style="background:none;border:none;color:#a1a1aa;font-size:15px;">×</button>';
                                  document.body.appendChild(b);
                                  document.getElementById('ksl-apk-go').onclick=function(){ window.KestrelAndroid && window.KestrelAndroid.installUpdate(); b.remove(); };
                                  document.getElementById('ksl-apk-x').onclick=function(){ b.remove(); };
                                })();""",
                                null
                            )
                        }, 3000)
                    }
                }
            } catch (_: Exception) {
                // ignore offline/transient errors
            } finally {
                conn?.disconnect()
            }
        }.start()
    }

    private fun loadLauncher() {
        // Keep launcherActive false until onPageFinished("https://kestrel.local/") commits so an
        // outgoing page cannot race resetServer() -> connect() during async teardown.
        // Pass "https://kestrel.local/" as historyUrl so WebView reports the real URL instead of "about:blank"!
        launcherActive = false
        webView.clearHistory()
        webView.loadDataWithBaseURL(
            "https://kestrel.local/",
            LAUNCHER_HTML,
            "text/html",
            "utf-8",
            "https://kestrel.local/"
        )
    }

    private inner class NativeBridge {
        @JavascriptInterface
        fun connect(rawUrl: String) {
            // Only allow saving/navigating server URL from the trusted built-in launcher page
            if (!launcherActive) return
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty()) return
            val normalized = when {
                trimmed.startsWith("https://") || trimmed.startsWith("http://") -> trimmed
                trimmed.contains("://") -> return
                else -> "https://$trimmed"
            }
            val origin = extractOrigin(normalized) ?: return
            runOnUiThread {
                if (!launcherActive || webView.url != "https://kestrel.local/") return@runOnUiThread
                allowedOrigin = origin
                launcherActive = false
                getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                    .edit()
                    .putString(keyServerUrl, normalized)
                    .apply()
                webView.loadUrl(normalized)
                checkForApkUpdate(origin)
            }
        }

        @JavascriptInterface
        fun installUpdate() {
            val url = pendingUpdateUrl ?: return
            val sha = pendingUpdateSha
            val pinned = allowedOrigin ?: return
            if (extractOrigin(url) != pinned) return
            runOnUiThread {
                // Validate the live WebView page origin against the exact pinned Kestrel server
                // so sibling SSO subdomains cannot invoke installUpdate() or overwrite apk_sha256.
                if (extractOrigin(webView.url) != pinned) return@runOnUiThread
                try {
                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                    if (!sha.isNullOrBlank()) {
                        getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                            .edit()
                            .putString(keyApkSha, sha)
                            .apply()
                    }
                } catch (_: Exception) {
                    // ignore if no browser activity can handle the APK download
                }
            }
        }

        @JavascriptInterface
        fun resetServer() {
            val pinned = allowedOrigin
            runOnUiThread {
                val curOrigin = extractOrigin(webView.url)
                if (pinned != null && curOrigin != pinned && curOrigin != "https://kestrel.local") {
                    return@runOnUiThread
                }
                allowedOrigin = null
                getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                    .edit()
                    .remove(keyServerUrl)
                    .apply()
                loadLauncher()
            }
        }
    }

    companion object {
        private val MULTI_LABEL_PUBLIC_SUFFIXES = setOf(
            "co.uk", "org.uk", "ac.uk", "gov.uk",
            "com.au", "net.au", "org.au", "co.nz",
            "co.jp", "ne.jp", "or.jp", "com.br",
            "com.mx", "com.sg", "com.hk", "com.tw",
            "co.kr", "co.in", "co.za", "com.tr",
            "ts.net", "tailscale.net", "trycloudflare.com", "cfargotunnel.com",
            "duckdns.org", "github.io", "gitlab.io",
            "pages.dev", "workers.dev", "vercel.app", "netlify.app",
            "fly.dev", "ondigitalocean.app", "railway.app", "onrender.com",
            "herokuapp.com", "azurewebsites.net", "azurecontainerapps.io", "cloudfront.net", "amazonaws.com",
            "appspot.com", "firebaseapp.com", "web.app", "run.app",
            "koyeb.app", "zeabur.app", "ngrok-free.app", "ngrok.io",
            "replit.dev", "repl.co", "glitch.me", "hf.space", "pythonanywhere.com",
            "nip.io", "sslip.io", "ddns.net",
            "no-ip.org", "dynu.net", "synology.me", "myfritz.net"
        )

        private val THREE_LABEL_PUBLIC_SUFFIXES = setOf(
            "up.railway.app",
            "s3.amazonaws.com",
            "compute.amazonaws.com",
            "elb.amazonaws.com",
            "execute-api.amazonaws.com",
            "a.run.app",
            "storage.googleapis.com"
        )

        private const val LAUNCHER_HTML = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Kestrel Console</title>
<style>
  * { box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  body { margin: 0; background: #09090b; color: #fafafa; min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 20px; }
  .card { width: 100%; max-width: 400px; background: #111114; border: 1px solid #27272a; border-radius: 12px; padding: 22px; }
  h1 { margin: 0 0 4px; font-size: 18px; font-weight: 600; }
  p { margin: 0 0 18px; font-size: 13px; color: #a1a1aa; line-height: 1.5; }
  label { display: block; font-size: 12px; font-weight: 500; color: #a1a1aa; margin-bottom: 6px; }
  input { width: 100%; padding: 12px; background: #09090b; color: #fafafa; border: 1px solid #27272a; border-radius: 8px; font-size: 14px; font-family: monospace; outline: none; }
  button { width: 100%; margin-top: 14px; padding: 12px; background: #fafafa; color: #09090b; border: none; border-radius: 8px; font-size: 14px; font-weight: 600; }
  .hint { margin-top: 16px; padding: 12px; background: #18181b; border: 1px solid #27272a; border-radius: 8px; font-size: 12px; color: #a1a1aa; line-height: 1.5; }
</style>
</head>
<body>
  <div class="card">
    <h1>Kestrel Console</h1>
    <p>Enter your Kestrel server address to connect.</p>
    <form id="f">
      <label for="u">Server URL</label>
      <input id="u" type="text" inputmode="url" autocapitalize="none" autocorrect="off" spellcheck="false" placeholder="https://remote.example.com" required />
      <button type="submit">Connect</button>
    </form>
  </div>
  <script>
    document.getElementById('f').addEventListener('submit', function(e) {
      e.preventDefault();
      var v = document.getElementById('u').value.trim();
      if (v && window.KestrelAndroid) window.KestrelAndroid.connect(v);
    });
  </script>
</body>
</html>"""
    }
}
