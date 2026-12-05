# JNA references AWT classes that Android does not ship; R8 full mode would
# otherwise report them as missing.
-dontwarn java.awt.**
# Structure.FieldOrder matches field names as strings, and JNA binds registered
# interface and method names to exported symbols.
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure { *; }
-keep class * implements com.sun.jna.Callback { *; }
-keep class * implements com.sun.jna.Library { *; }
# Generated uniffi bindings (presentation core, ffi and remote core) register native methods by name.
-keep class com.ferrex.presentation.** { *; }
-keep class com.ferrex.remote.** { *; }
