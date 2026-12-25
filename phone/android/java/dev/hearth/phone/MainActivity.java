package dev.hearth.phone;

import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import dev.hyperpane.HyperpaneActivity;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/** Hands the app two things through its own folder: the phone's name, and a code another app shared with it. */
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
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        take(intent);
    }

    private void take(Intent intent) {
        if (intent == null || !Intent.ACTION_SEND.equals(intent.getAction())) {
            return;
        }
        String text = intent.getStringExtra(Intent.EXTRA_TEXT);
        if (text != null && text.length() <= MOST && text.strip().startsWith("HEARTH1/")) {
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
