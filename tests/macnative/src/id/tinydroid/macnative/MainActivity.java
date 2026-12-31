package id.tinydroid.macnative;
import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import android.widget.TextView;
/** Milestone 4 smoke app: loads an arm64 JNI library and shows what it returns. */
public class MainActivity extends Activity {
    static { System.loadLibrary("macnative"); }
    static native int value();
    static native String name();
    @Override protected void onCreate(Bundle b) {
        super.onCreate(b);
        int v = value();
        String s = name();
        Log.i("MacNative", "value=" + v + " name=" + s);
        TextView t = new TextView(this);
        t.setPadding(40, 40, 40, 40);
        t.setText("Tinydroid macOS native test\nvalue=" + v + "\nname=" + s);
        setContentView(t);
    }
}
