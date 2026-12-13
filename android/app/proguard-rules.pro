# Preserve JNI entrypoints and Rust-to-Kotlin callbacks when R8 shrinking is enabled.
-keep class com.fastmojo.app.CoreBridge {
    *;
}

-keepclasseswithmembers class com.fastmojo.app.** {
    native <methods>;
}

# Preserve WebView @JavascriptInterface bridge methods.
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}
