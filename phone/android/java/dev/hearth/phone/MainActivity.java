package dev.hearth.phone;

import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.view.MotionEvent;
import android.view.WindowManager;
import dev.hyperpane.HyperpaneActivity;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/** Hands the app through its own folder: the phone's name, a code the camera read, and one another app shared. */
public class MainActivity extends HyperpaneActivity {
    /** Longer than any code; anything longer is none. */
    private static final int MOST = 2000;

    @Override
    protected void onCreate(Bundle saved) {
        String name = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        put("phone.txt", name == null || name.isBlank() ? Build.MODEL : name);
        if (saved == null) {
            take(getIntent());
        }
        super.onCreate(saved);
        // A tap on Allow must be a tap on what the person sees.
        getWindow().getDecorView().setFilterTouchesWhenObscured(true);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            getWindow().setHideOverlayWindows(true);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setRecentsScreenshotEnabled(false);
        } else {
            // Older ones have only this, which also refuses screenshots.
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        }
    }

    /** Android 11 cannot hide other apps' windows: while one lies over any part of this one, no tap counts. */
    @Override
    public boolean dispatchTouchEvent(MotionEvent e) {
        boolean covered = (e.getFlags() & (MotionEvent.FLAG_WINDOW_IS_OBSCURED | MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED)) != 0;
        if (covered && Build.VERSION.SDK_INT < Build.VERSION_CODES.S && e.getActionMasked() == MotionEvent.ACTION_DOWN) {
            return true;
        }
        return super.dispatchTouchEvent(e);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        take(intent);
    }

    private void take(Intent intent) {
        if (intent == null || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        if (Intent.ACTION_VIEW.equals(intent.getAction())) {
            String link = intent.getDataString();
            if (link != null && link.length() <= MOST && link.startsWith("hearth://")) {
                put("scanned.txt", link);
            }
            return;
        }
        if (!Intent.ACTION_SEND.equals(intent.getAction())) {
            return;
        }
        String text;
        try {
            text = intent.getStringExtra(Intent.EXTRA_TEXT);
        } catch (RuntimeException e) {
            // What another app put in it cannot be read.
            return;
        }
        if (text != null && text.length() <= MOST && (text.strip().startsWith("HEARTH1/") || text.strip().startsWith("hearth://"))) {
            put("shared.txt", text);
        }
    }

    private void put(String file, String text) {
        File whole = new File(getFilesDir(), file);
        File part = new File(getFilesDir(), file + ".new");
        try {
            Files.write(part.toPath(), text.getBytes(StandardCharsets.UTF_8));
            Files.move(part.toPath(), whole.toPath(), StandardCopyOption.REPLACE_EXISTING);
        } catch (IOException e) {
            android.util.Log.w("hearth", "not kept: " + file, e);
        }
    }
}
