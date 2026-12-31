// Minimal arm64 native library for the macOS port milestones: no Android APIs, only the JNI exported names.
int Java_id_tinydroid_macnative_MainActivity_value(void *env, void *obj) { return 42; }
// Return a Java string through JNIEnv->NewStringUTF (index 167 in JNINativeInterface on Android 11).
void *Java_id_tinydroid_macnative_MainActivity_name(void *env, void *obj) {
    void **t = *(void ***)env;
    void *(*NewStringUTF)(void *, const char *) = (void *(*)(void *, const char *))t[167];
    return NewStringUTF(env, "arm64-native-ok");
}
