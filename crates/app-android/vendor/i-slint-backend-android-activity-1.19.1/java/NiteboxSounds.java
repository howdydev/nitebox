// Nitebox: short interface sounds (focus ticks, clicks, the Surprise me
// reel) through a SoundPool. The Rust side (app-desktop/src/sounds.rs)
// writes the sounds as WAV files and calls these static methods (JNI).
// Part of the UI sounds experiment: remove this file, its line in build.rs
// and sounds.rs to drop the feature.

package dev.slint.android;

import android.media.AudioAttributes;
import android.media.SoundPool;

public final class NiteboxSounds {
    static SoundPool sPool;
    static int[] sIds = new int[0];

    /** Load the sounds (WAV paths, in the app's Sound order). */
    public static synchronized void init(String[] paths) {
        if (sPool != null) {
            return;
        }
        AudioAttributes attrs = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build();
        sPool = new SoundPool.Builder().setMaxStreams(4).setAudioAttributes(attrs).build();
        sIds = new int[paths.length];
        for (int i = 0; i < paths.length; i++) {
            sIds[i] = sPool.load(paths[i], 1);
        }
    }

    /** Play sound `index` at `volume` (0..1). Silent until it has loaded. */
    public static synchronized void play(int index, float volume) {
        if (sPool == null || index < 0 || index >= sIds.length) {
            return;
        }
        sPool.play(sIds[index], volume, volume, 1, 0, 1.0f);
    }
}
