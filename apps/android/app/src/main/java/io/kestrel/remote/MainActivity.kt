package io.kestrel.remote

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.os.Bundle
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity

/**
 * Ultra-lightweight native Android shell for Kestrel Remote Desktop (~1.5 MB APK).
 * Supports Pangolin HTTPS tunnels, Tailscale/WireGuard VPNs, and local LAN servers,
 * keeps screen awake during remote sessions, and grants WebView camera access for Public-PC QR login.
 */
class MainActivity : AppCompatActivity() {

    private lateinit var webView: WebView
    private val prefsName = "kestrel_android_prefs"
    private val keyServerUrl = "server_url"

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.statusBarColor = Color.parseColor("#09090B")
        window.navigationBarColor = Color.parseColor("#09090B")

        webView = WebView(this).apply {
            setBackgroundColor(Color.parseColor("#09090B"))
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.mediaPlaybackRequiresUserGesture = false
            settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
            settings.useWideViewPort = true
            settings.loadWithOverviewMode = true
            webViewClient = WebViewClient()
            webChromeClient = object : WebChromeClient() {
                override fun onPermissionRequest(request: PermissionRequest) {
                    runOnUiThread { request.grant(request.resources) }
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

        val saved = getSharedPreferences(prefsName, Context.MODE_PRIVATE).getString(keyServerUrl, null)
        if (!saved.isNullOrBlank()) {
            webView.loadUrl(saved)
        } else {
            loadLauncher()
        }
    }

    private fun loadLauncher() {
        webView.loadDataWithBaseURL("https://kestrel.local/", LAUNCHER_HTML, "text/html", "utf-8", null)
    }

    private inner class NativeBridge {
        @JavascriptInterface
        fun connect(rawUrl: String) {
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty()) return
            val normalized = if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
                trimmed
            } else {
                "https://$trimmed"
            }
            getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                .edit()
                .putString(keyServerUrl, normalized)
                .apply()
            runOnUiThread { webView.loadUrl(normalized) }
        }

        @JavascriptInterface
        fun resetServer() {
            getSharedPreferences(prefsName, Context.MODE_PRIVATE)
                .edit()
                .remove(keyServerUrl)
                .apply()
            runOnUiThread { loadLauncher() }
        }
    }

    companion object {
        private const val LAUNCHER_HTML = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
<title>Kestrel Mobile</title>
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
    <h1>Kestrel Mobile</h1>
    <p>Enter your private Kestrel server URL (Pangolin tunnel, Tailscale/WireGuard VPN, or local LAN).</p>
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
