package dev.hearth.phone;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.view.MotionEvent;
import android.view.WindowManager;
import dev.hyperpane.HyperpaneActivity;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/**
 * Hands the app through its own folder: the phone's name, a code the camera read, one another app shared, and the
 * conversation a notification was tapped for. It also sets going what watches while the app is off the screen.
 */
public class MainActivity extends HyperpaneActivity {
    /** Longer than any code; anything longer is none. */
    private static final int MOST = 2000;
    /** How often, while no PC is connected yet, it looks whether one is by now. */
    private static final long LOOK_FOR_A_PC = 2000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private Runnable watch;

    @Override
    protected void onCreate(Bundle saved) {
        watch = this::watch;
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
    protected void onStart() {
        super.onStart();
        WatchService.screen(true);
        Watch.look(true);
        WatchService.clearNotices(this);
    }

    @Override
    protected void onResume() {
        super.onResume();
        watch();
    }

    @Override
    protected void onPause() {
        main.removeCallbacks(watch);
        super.onPause();
    }

    @Override
    protected void onStop() {
        // The last PC was disconnected: there is nothing to watch.
        if (!paired(this)) {
            stopService(new Intent(this, WatchService.class));
        } else {
            WatchService.screen(false);
            Watch.look(false);
        }
        super.onStop();
    }

    /** Whether this phone is connected to a PC. */
    static boolean paired(Context context) {
        String[] files = context.getFilesDir().list();
        if (files != null) {
            for (String file : files) {
                if (file.startsWith("pc-") && file.endsWith(".json")) {
                    return true;
                }
            }
        }
        return false;
    }

    /** Starts the watching, once there is a PC to watch and the person lets Hearth tell them of it. */
    private void watch() {
        if (!paired(this)) {
            main.postDelayed(watch, LOOK_FOR_A_PC);
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            // Asked once; later it is turned on in Android's settings.
            SharedPreferences kept = getPreferences(MODE_PRIVATE);
            if (!kept.getBoolean("asked_to_notify", false)) {
                kept.edit().putBoolean("asked_to_notify", true).apply();
                requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
            }
            return;
        }
        try {
            startForegroundService(new Intent(this, WatchService.class));
        } catch (RuntimeException e) {
            android.util.Log.w("hearth", "not watching", e);
        }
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
        Uri at = intent.getData();
        if (at != null && "hearth-open".equals(at.getScheme())) {
            // A notification was tapped. The app opens only what it knows.
            String pc = at.getAuthority();
            String session = at.getLastPathSegment();
            if (isPlain(pc) && isPlain(session) && pc.length() + session.length() <= MOST) {
                put("open.txt", pc + "\n" + session);
            }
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

    private static boolean isPlain(String s) {
        if (s == null || s.isEmpty()) {
            return false;
        }
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c < 0x20 || c == 0x7f) {
                return false;
            }
        }
        return true;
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
