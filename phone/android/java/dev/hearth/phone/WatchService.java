package dev.hearth.phone;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.Uri;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.service.notification.StatusBarNotification;
import java.io.File;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;

/**
 * Keeps {@link Watch} alive while the app is off the screen, and shows what it finds: an agent that needs you, one that
 * finished. The phone is kept awake while a PC answers, and no longer than {@link #AWAY_AFTER} when none does.
 */
public class WatchService extends Service {
    private static final String PAUSE = "dev.hearth.phone.PAUSE";
    /** Also the channels' ids: what a person set for one stays with it. */
    private static final String WATCHING = "watching";
    private static final String NEEDS_YOU = "needs_you";
    private static final String FINISHED = "finished";
    /** The permanent notification; all others have {@link #NOTICE} and are told apart by their tags. */
    private static final int STANDING = 1;
    private static final int NOTICE = 2;
    private static final long AWAY_AFTER = 2 * 60 * 1000;

    /** Both used on the main thread only. */
    private static WatchService running;
    private static boolean onScreen;

    private final Handler main = new Handler(Looper.getMainLooper());
    /** The names of the PCs heard of, by their keys, and those that answer. */
    private final Map<String, String> names = new LinkedHashMap<>();
    private final Set<String> answering = new HashSet<>();
    private Runnable letSleep;
    private PowerManager.WakeLock awake;
    private ConnectivityManager.NetworkCallback networks;
    private NotificationManager notifications;
    private Thread reader;
    private String shown = "";
    private volatile boolean over;

    /** The app came to the screen or left it. */
    static void screen(boolean on) {
        onScreen = on;
        if (running != null) {
            if (on) {
                running.restOnScreen();
            } else {
                running.lookAnew();
            }
        }
    }

    /** What was said of the agents is taken back: the person is looking at them. */
    static void clearNotices(Context context) {
        NotificationManager all = context.getSystemService(NotificationManager.class);
        for (StatusBarNotification one : all.getActiveNotifications()) {
            if (one.getId() == NOTICE) {
                all.cancel(one.getTag(), NOTICE);
            }
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        notifications = getSystemService(NotificationManager.class);
        channel(WATCHING, "Watching your PC", NotificationManager.IMPORTANCE_LOW);
        channel(NEEDS_YOU, "An agent needs you", NotificationManager.IMPORTANCE_HIGH);
        channel(FINISHED, "An agent finished", NotificationManager.IMPORTANCE_DEFAULT);
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "hearth:watch");
        awake.setReferenceCounted(false);
        letSleep = () -> {
            if (awake.isHeld()) {
                awake.release();
            }
        };
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && PAUSE.equals(intent.getAction())) {
            return stop();
        }
        try {
            startForeground(STANDING, standing(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        } catch (RuntimeException e) {
            // Android does not always let an app come back by itself; it does when Hearth is opened.
            android.util.Log.w("hearth", "not watching", e);
            return stop();
        }
        if (!MainActivity.paired(this)) {
            return stop();
        }
        if (running == null) {
            begin();
        }
        return START_STICKY;
    }

    private int stop() {
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
        return START_NOT_STICKY;
    }

    private void begin() {
        running = this;
        Watch.begin(getFilesDir().getPath());
        if (!onScreen) {
            lookAnew();
        }
        reader = new Thread(() -> {
            while (!over) {
                String event = Watch.next();
                if (event == null) {
                    return;
                }
                main.post(() -> heard(event));
            }
        }, "hearth-watch");
        reader.start();
        networks = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network network) {
                main.post(() -> {
                    if (!over && !onScreen) {
                        stayAwakeForAWhile();
                        Watch.retry();
                    }
                });
            }
        };
        // Any network, also a Wi-Fi without the internet and a VPN: the PC may be on either.
        NetworkRequest any = new NetworkRequest.Builder().removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build();
        getSystemService(ConnectivityManager.class).registerNetworkCallback(any, networks);
    }

    @Override
    public void onDestroy() {
        over = true;
        main.removeCallbacksAndMessages(null);
        if (running == this) {
            running = null;
            Watch.end();
        }
        if (reader != null) {
            try {
                reader.join(500);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            reader = null;
        }
        if (networks != null) {
            getSystemService(ConnectivityManager.class).unregisterNetworkCallback(networks);
        }
        letSleep.run();
        super.onDestroy();
    }

    /** While the app is on screen the watcher rests and holds no wake lock. */
    private void restOnScreen() {
        answering.clear();
        main.removeCallbacks(letSleep);
        letSleep.run();
    }

    /** Every PC is asked anew: the phone stays awake for the answers, however they were before. */
    private void lookAnew() {
        answering.clear();
        // What the person disconnected meanwhile is no longer named.
        names.keySet().removeIf(pc -> !new File(getFilesDir(), "pc-" + pc + ".json").exists());
        stayAwakeForAWhile();
        show();
    }

    private void stayAwakeForAWhile() {
        if (onScreen) {
            return;
        }
        awake.acquire();
        main.removeCallbacks(letSleep);
        if (answering.isEmpty()) {
            main.postDelayed(letSleep, AWAY_AFTER);
        }
    }

    /** One event of {@link Watch#next}. */
    private void heard(String event) {
        if (over) {
            return;
        }
        String[] f = event.split("\n", -1);
        if (f.length == 3 && ("here".equals(f[0]) || "away".equals(f[0]))) {
            names.put(f[1], f[2]);
            if ("here".equals(f[0])) {
                if (!onScreen) {
                    answering.add(f[1]);
                    main.removeCallbacks(letSleep);
                    awake.acquire();
                }
            } else if (answering.remove(f[1]) && answering.isEmpty()) {
                main.postDelayed(letSleep, AWAY_AFTER);
            }
            show();
        } else if (f.length == 6 && ("needs_you".equals(f[0]) || "finished".equals(f[0]))) {
            // Looked at already, or about to be: the app says it itself.
            if (!onScreen) {
                tell("needs_you".equals(f[0]), f[1], f[2], f[3], f[4], f[5]);
            }
        } else if (f.length == 3 && "clear".equals(f[0])) {
            notifications.cancel(f[1] + "/" + f[2], NOTICE);
        }
    }

    private void channel(String id, String name, int importance) {
        notifications.createNotificationChannel(new NotificationChannel(id, name, importance));
    }

    private Notification.Builder notification(String channel, String title) {
        return new Notification.Builder(this, channel)
                .setSmallIcon(getResources().getIdentifier("notice", "drawable", getPackageName()))
                .setContentTitle(title);
    }

    /** The permanent, quiet one. */
    private Notification standing() {
        String title = names.isEmpty() ? "Watching your PC" : "Watching " + String.join(", ", names.values());
        String text = !names.isEmpty() && answering.isEmpty() ? "Out of reach" : "Tells you when an agent needs you or finishes";
        shown = title + "\n" + text;
        Intent pause = new Intent(this, WatchService.class).setAction(PAUSE);
        PendingIntent paused = PendingIntent.getService(this, 0, pause, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Intent open = new Intent(this, MainActivity.class);
        return notification(WATCHING, title)
                .setContentText(text)
                .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .addAction(new Notification.Action.Builder(null, "Pause until I open Hearth", paused).build())
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
                .build();
    }

    private void show() {
        String before = shown;
        Notification now = standing();
        if (!shown.equals(before)) {
            notifications.notify(STANDING, now);
        }
    }

    private void tell(boolean needsYou, String pc, String pcName, String session, String title, String project) {
        String channel = needsYou ? NEEDS_YOU : FINISHED;
        String what = needsYou ? "An agent needs you" : "An agent finished";
        String where = project.isEmpty() ? pcName : project + " · " + pcName;
        // The address makes each session's tap its own; nothing but the app's own screen takes it.
        Uri at = new Uri.Builder().scheme("hearth-open").authority(pc).appendPath(session).build();
        Intent open = new Intent(this, MainActivity.class).setData(at).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent tap = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        // On a locked screen: that there is something, not what it is about.
        Notification anyone = notification(channel, what).build();
        Notification whole = notification(channel, needsYou ? title + " needs you" : title + " finished")
                .setContentText(where)
                .setContentIntent(tap)
                .setAutoCancel(true)
                .setCategory(needsYou ? Notification.CATEGORY_MESSAGE : Notification.CATEGORY_STATUS)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(anyone)
                .build();
        notifications.notify(pc + "/" + session, NOTICE, whole);
    }
}
