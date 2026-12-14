# Preserve JNI entrypoints, Kotlin object instances, and Rust-to-Kotlin callbacks
# (including @JvmStatic runOfflineOcr, onProjectorKeepAwakeChanged, and native methods).
-keep class com.fastmojo.app.CoreBridge {
    *;
}

-keepclasseswithmembers class com.fastmojo.app.** {
    native <methods>;
}

# Preserve Android shell and bridge public entrypoints across R8 shrinking.
-keep class com.fastmojo.app.PdfOcrBridge {
    public *;
}

-keep class com.fastmojo.app.MainActivity {
    public <init>();
    public *;
}

-keep class com.fastmojo.app.StreamingService {
    public <init>();
    public *;
}

-keep class com.fastmojo.app.ShareCastBridge {
    public *;
}

# Keep Google ML Kit Text Recognition and Play Services Tasks entrypoints used
# reflectively by the bundled Latin OCR model without broad -dontwarn suppression.
-keep class com.google.mlkit.vision.text.** { *; }
-keep class com.google.mlkit.vision.common.** { *; }
-keep class com.google.mlkit.common.** { *; }
-keep class com.google.android.gms.tasks.** { public *; }
-keep class com.google.android.gms.common.annotation.KeepName
-keep @com.google.android.gms.common.annotation.KeepName class *
-keepclassmembers class * {
    @com.google.android.gms.common.annotation.KeepName *;
}
