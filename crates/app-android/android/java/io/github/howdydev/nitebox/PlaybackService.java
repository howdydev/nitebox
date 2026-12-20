// Phones: keeps Nitebox running while a video plays out of sight (screen
// off, another app in front), with a notification that has Play / Pause.
// Started and stopped by the app (NiteboxExo.startPlayback / stopPlayback);
// the button sends ACTION_TOGGLE back to the app as a broadcast. This is the
// APK's only classes.dex code: the rest of the Java lives in the dex the
// native library loads itself, so it can't be named in the manifest.

package io.github.howdydev.nitebox;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.os.Build;
import android.os.IBinder;

public final class PlaybackService extends Service {
    static final String CHANNEL = "playback";
    static final String ACTION_TOGGLE = "io.github.howdydev.nitebox.TOGGLE";
    static final int ID = 1;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String title = intent != null ? intent.getStringExtra("title") : null;
        boolean paused = intent != null && intent.getBooleanExtra("paused", false);
        Notification n = build(title == null || title.isEmpty() ? "Nitebox" : title, paused);
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(ID, n, 2 /* ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK */);
            } else {
                startForeground(ID, n);
            }
        } catch (Throwable t) {
            android.util.Log.w("Nitebox", "foreground", t);
            stopSelf();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Swiped away from recents: nothing should keep playing.
        stopSelf();
        super.onTaskRemoved(rootIntent);
    }

    private Notification build(String title, boolean paused) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm != null && nm.getNotificationChannel(CHANNEL) == null) {
            NotificationChannel ch = new NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW);
            ch.setShowBadge(false);
            nm.createNotificationChannel(ch);
        }
        int immutable = PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT;
        Intent toggle = new Intent(ACTION_TOGGLE).setPackage(getPackageName());
        PendingIntent togglePi = PendingIntent.getBroadcast(this, 1, toggle, immutable);
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent openPi = open == null ? null : PendingIntent.getActivity(this, 2, open, immutable);
        Notification.Builder b = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(paused ? android.R.drawable.ic_media_pause : android.R.drawable.ic_media_play)
                .setContentTitle(title)
                .setContentText(paused ? "Paused" : "Playing")
                .setOngoing(!paused)
                .setShowWhen(false)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .addAction(new Notification.Action.Builder(
                        null, paused ? "Play" : "Pause", togglePi).build());
        if (openPi != null) {
            b.setContentIntent(openPi);
        }
        return b.build();
    }
}
