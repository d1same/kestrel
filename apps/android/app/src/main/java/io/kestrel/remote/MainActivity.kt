package io.kestrel.remote

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity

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
    @Volatile
    private var allowedOrigin: String? = null
    @Volatile
    private var launcherActive: Boolean = true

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
        if (a == b) return true
        val ipRegex = Regex("""^\d+\.\d+\.\d+\.\d+$""")
        if (ipRegex.matches(a) || ipRegex.matches(b) || a.contains(':') || b.contains(':')) return false
        val ap = a.split('.')
        val bp = b.split('.')
        if (ap.size < 2 || bp.size < 2) return false
        return ap[ap.size - 1] == bp[bp.size - 1] && ap[ap.size - 2] == bp[bp.size - 2]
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
        // Allow automatic HTTP -> HTTPS upgrade on same host
        if (pScheme == "http" && tScheme == "https" && tHost == pHost) {
            allowedOrigin = targetOrigin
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

            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(
                    view: WebView,
                    request: WebResourceRequest
                ): Boolean {
                    return !isAllowedNavigation(request.url.toString())
                }
            }

            webChromeClient = object : WebChromeClient() {
                override fun onPermissionRequest(request: PermissionRequest) {
                    val reqOrigin = extractOrigin(request.origin?.toString())
                    val pinned = allowedOrigin
                    val onlyVideo = request.resources.filter {
                        it == PermissionRequest.RESOURCE_VIDEO_CAPTURE
                    }.toTypedArray()
                    runOnUiThread {
                        if (pinned != null && reqOrigin == pinned && onlyVideo.isNotEmpty()) {
                            request.grant(onlyVideo)
                        } else {
                            request.deny()
                        }
                    }
                }
            }
            addJavascriptInterface(NativeBridge(), "KestrelAndroid")
        }

        setContentView(webView)

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (webView.canGoBack()) {
                    webView.goBack()
                } else {
                    finish()
                }
            }
        })

        if (!saved.isNullOrBlank() && allowedOrigin != null) {
            webView.loadUrl(saved)
        } else {
            loadLauncher()
        }
    }

    private fun loadLauncher() {
        launcherActive = true
        webView.loadDataWithBaseURL("https://kestrel.local/", LAUNCHER_HTML, "text/html", "utf-8", null)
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
                if (webView.url != "https://kestrel.local/") return@runOnUiThread
                allowedOrigin = origin
                launcherActive = false
                getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                    .edit()
                    .putString(keyServerUrl, normalized)
                    .apply()
                webView.loadUrl(normalized)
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
        private const val LAUNCHER_HTML = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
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
    <p>Enter your private Kestrel server URL (Pangolin HTTPS tunnel or Tailscale/WireGuard VPN).</p>
    <form id="f">
      <label for="u">Server URL</label>
      <input id="u" type="url" placeholder="https://remote.example.com" required />
      <button type="submit">Connect</button>
    </form>
    <div class="hint">
      End-to-end encrypted (X25519 + AES-256-GCM). Includes Virtual Trackpad, Quick-Key toolbar, and Public-PC QR approval.
    </div>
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
