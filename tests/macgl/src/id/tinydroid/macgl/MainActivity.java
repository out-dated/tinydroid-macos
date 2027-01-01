package id.tinydroid.macgl;
import android.app.Activity;
import android.opengl.GLSurfaceView;
import android.opengl.GLES20;
import android.os.Bundle;
import android.util.Log;
import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;
/** GPU smoke app for the macOS port: clears the screen to green through OpenGL ES 2 and logs the renderer. */
public class MainActivity extends Activity {
    @Override protected void onCreate(Bundle b) {
        super.onCreate(b);
        GLSurfaceView v = new GLSurfaceView(this);
        v.setEGLContextClientVersion(2);
        v.setRenderer(new GLSurfaceView.Renderer() {
            @Override public void onSurfaceCreated(GL10 gl, EGLConfig c) {
                GLES20.glClearColor(0.0f, 0.8f, 0.2f, 1.0f);
                Log.i("MacGL", "renderer=" + GLES20.glGetString(GLES20.GL_RENDERER));
            }
            @Override public void onSurfaceChanged(GL10 gl, int w, int h) { GLES20.glViewport(0, 0, w, h); }
            @Override public void onDrawFrame(GL10 gl) { GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT); }
        });
        setContentView(v);
    }
}
