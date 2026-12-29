package id.web.frendi.awandrive

import android.graphics.Color
import android.os.Bundle
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // Keep the page clear of the status bar, the navigation bar, cutouts and the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime(),
            )
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
    }

    override fun onWebViewCreate(webView: WebView) {
        webView.addJavascriptInterface(Bars(), "AwanBars")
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
