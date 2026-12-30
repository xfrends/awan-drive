package id.web.frendi.awandrive

import android.Manifest
import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import org.json.JSONObject

class MainActivity : TauriActivity() {
    /** A pairing code the camera app opened this app with, until the page takes it. */
    @Volatile private var pairingCode: String? = null

    private var page: WebView? = null

    /** The page pairs with what was scanned (`devices.ts`). */
    private val scanner = registerForActivityResult(ScanContract()) { result ->
        val code = result.contents ?: return@registerForActivityResult
        page?.evaluateJavascript("dispatchEvent(new CustomEvent('awan-scanned', { detail: ${JSONObject.quote(code)} }))", null)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) keepCode(intent)
        // Keep the page clear of the status bar, the navigation bar, cutouts and the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime(),
            )
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        keepCode(intent)
    }

    private fun keepCode(intent: Intent?) {
        if (intent?.action == Intent.ACTION_VIEW && intent.data?.scheme == "awandrive") pairingCode = intent.dataString
    }

    override fun onWebViewCreate(webView: WebView) {
        page = webView
        webView.addJavascriptInterface(Bars(), "AwanBars")
        webView.addJavascriptInterface(Remote(), "AwanRemote")
    }

    /** For the page of paired computers (`devices.ts`). */
    inner class Remote {
        @JavascriptInterface
        fun takeCode(): String? = pairingCode.also { pairingCode = null }

        /** Asks for the camera the first time. */
        @JavascriptInterface
        fun scan() = runOnUiThread {
            scanner.launch(
                ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt(getString(R.string.remote_scan)).setBeepEnabled(false).setOrientationLocked(false),
            )
        }

        /** Before a web page of a computer opens in the browser. */
        @JavascriptInterface
        fun keepRunning() = runOnUiThread {
            // Without the permission it runs all the same, only without a notification.
            if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
            RemoteService.start(this@MainActivity)
        }
    }

    override fun onStop() {
        super.onStop()
        // Buckets may have been added, renamed or removed: the Files app lists them again.
        contentResolver.notifyChange(BucketsProvider.ROOTS, null)
    }

    /** Called by each page (`mobile.ts`), so the area behind the system bars matches it. */
    inner class Bars {
        @JavascriptInterface
        fun paint(red: Int, green: Int, blue: Int) = runOnUiThread {
            findViewById<View>(android.R.id.content).setBackgroundColor(Color.rgb(red, green, blue))
            val light = red * 299 + green * 587 + blue * 114 > 128_000
            WindowCompat.getInsetsController(window, window.decorView).run {
                isAppearanceLightStatusBars = light
                isAppearanceLightNavigationBars = light
            }
        }
    }
}
