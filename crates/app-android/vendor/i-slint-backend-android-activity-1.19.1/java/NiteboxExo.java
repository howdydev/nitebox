// Nitebox: Media3 ExoPlayer as Android's playback engine. The Rust app
// drives it through these static methods (JNI) and polls state(); all
// player calls run on the main thread, as ExoPlayer requires. Video goes
// straight from the TV's hardware decoder to the native video layer
// (SurfaceView) under the UI; subtitles are handed to the UI as text.

package dev.slint.android;

import android.app.Activity;
import android.media.audiofx.DynamicsProcessing;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.SurfaceView;
import android.view.View;
import android.widget.FrameLayout;

import androidx.media3.common.C;
import androidx.media3.common.Format;
import androidx.media3.common.MediaItem;
import androidx.media3.common.MimeTypes;
import androidx.media3.common.PlaybackException;
import androidx.media3.common.PlaybackParameters;
import androidx.media3.common.Player;
import androidx.media3.common.TrackSelectionOverride;
import androidx.media3.common.TrackSelectionParameters;
import androidx.media3.common.Tracks;
import androidx.media3.common.VideoSize;
import androidx.media3.common.text.Cue;
import androidx.media3.common.text.CueGroup;
import androidx.media3.datasource.DefaultDataSource;
import androidx.media3.datasource.DefaultHttpDataSource;
import androidx.media3.exoplayer.DefaultRenderersFactory;
import androidx.media3.exoplayer.ExoPlayer;
import androidx.media3.exoplayer.analytics.AnalyticsListener;
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class NiteboxExo {
    static Activity sActivity;
    static SurfaceView sView;
    static ExoPlayer sPlayer;
    static Handler sMain;

    // The current item, to add subtitles to it later.
    static String sUrl;
    static Map<String, String> sHeaders = new HashMap<>();
    static final List<MediaItem.SubtitleConfiguration> sSubs = new ArrayList<>();

    // Snapshot for state(), written on the main thread.
    static volatile String sState = "";
    static volatile String sTracks = "";
    static volatile String sCues = "";
    static volatile String sError = "";
    static volatile String sDecoder = "";
    // Track ids (1-based per type) -> (group index, track index).
    static final List<int[]> sAudioIds = new ArrayList<>();
    static final List<int[]> sTextIds = new ArrayList<>();
    static Tracks sLastTracks = Tracks.EMPTY;
    static String[] sAudioLangs = new String[0];
    static String[] sTextLangs = new String[0];
    static boolean sTextOff = false;
    // Cue changes since the last cueLog(): "presentationUs\ttext" lines,
    // newlines in the text as \u0001. The app times them (subtitle delay).
    static final StringBuilder sCueLog = new StringBuilder();
    // Night mode: compress loud scenes on the player's audio session.
    static boolean sNight = false;
    // Dialogue boost: a speech EQ on the same DynamicsProcessing effect.
    static boolean sDialogue = false;
    static int sSession = C.AUDIO_SESSION_ID_UNSET;
    static DynamicsProcessing sDrc;
    // Picture (player Adjust panel): forced aspect (0 = the video's own),
    // fill (crop to screen), stretch, zoom factor.
    static float sAspect = 0;
    static boolean sFill = false;
    static boolean sStretch = false;
    static float sScale = 1;

    /** Called by SlintAndroidJavaHelper once the video layer exists. */
    static void attach(Activity activity, SurfaceView view) {
        sActivity = activity;
        sView = view;
        sMain = new Handler(Looper.getMainLooper());
        // Keep the picture right if the screen size changes.
        view.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            View parent = (View) v.getParent();
            if (parent != null && (parent.getWidth() != sParentW || parent.getHeight() != sParentH)) {
                sMain.post(NiteboxExo::layoutVideo);
            }
        });
    }

    static int sParentW = 0;
    static int sParentH = 0;

    /**
     * Size the video layer to the picture. ExoPlayer scales frames to fill
     * whatever surface it gets, so without this a 2.39:1 film (most 4K
     * WEB-DLs are 3840x1600) or an anamorphic one is stretched to 16:9.
     * mpv letterboxes itself, so it gets the full screen back.
     */
    static void layoutVideo() {
        if (sView == null) {
            return;
        }
        View parent = (View) sView.getParent();
        int pw = parent != null ? parent.getWidth() : 0;
        int ph = parent != null ? parent.getHeight() : 0;
        sParentW = pw;
        sParentH = ph;
        int w = FrameLayout.LayoutParams.MATCH_PARENT;
        int h = FrameLayout.LayoutParams.MATCH_PARENT;
        VideoSize vs = sPlayer != null ? sPlayer.getVideoSize() : VideoSize.UNKNOWN;
        if (sPlayer != null && !sStretch && pw > 0 && ph > 0 && vs.width > 0 && vs.height > 0) {
            float par = vs.pixelWidthHeightRatio > 0 ? vs.pixelWidthHeightRatio : 1f;
            float aspect = sAspect > 0 ? sAspect : vs.width * par / vs.height;
            float screen = (float) pw / ph;
            // Fit: touch the screen on one side; fill: cover it (crop).
            boolean wide = aspect > screen;
            float fw, fh;
            if (wide != sFill) {
                fw = pw;
                fh = pw / aspect;
            } else {
                fh = ph;
                fw = ph * aspect;
            }
            w = Math.max(1, Math.round(fw * sScale));
            h = Math.max(1, Math.round(fh * sScale));
        }
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(w, h, Gravity.CENTER);
        android.view.ViewGroup.LayoutParams cur = sView.getLayoutParams();
        if (cur instanceof FrameLayout.LayoutParams && cur.width == w && cur.height == h
                && ((FrameLayout.LayoutParams) cur).gravity == Gravity.CENTER) {
            return;
        }
        sView.setLayoutParams(lp);
    }

    /** Picture settings from the player's Adjust panel. */
    public static void setPicture(float aspect, boolean fill, boolean stretch, float scale) {
        post(() -> {
            sAspect = aspect;
            sFill = fill;
            sStretch = stretch;
            sScale = scale > 0 ? scale : 1;
            layoutVideo();
        });
    }

    private static void post(Runnable r) {
        if (sMain != null) {
            sMain.post(() -> {
                try {
                    r.run();
                } catch (Throwable t) {
                    sError = "ExoPlayer: " + t;
                }
            });
        }
    }

    private static ExoPlayer player() {
        if (sPlayer != null) {
            return sPlayer;
        }
        DefaultHttpDataSource.Factory http = new DefaultHttpDataSource.Factory()
                .setAllowCrossProtocolRedirects(true)
                .setConnectTimeoutMs(15000)
                .setReadTimeoutMs(20000)
                .setUserAgent("Nitebox");
        http.setDefaultRequestProperties(sHeaders);
        DefaultDataSource.Factory data = new DefaultDataSource.Factory(sActivity, http);
        DefaultRenderersFactory renderers = new DefaultRenderersFactory(sActivity)
                .setEnableDecoderFallback(true)
                .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_OFF);
        sPlayer = new ExoPlayer.Builder(sActivity, renderers)
                .setMediaSourceFactory(new DefaultMediaSourceFactory(data))
                .build();
        sPlayer.addListener(new Player.Listener() {
            @Override
            public void onCues(CueGroup group) {
                StringBuilder b = new StringBuilder();
                for (Cue c : group.cues) {
                    if (c.text == null) {
                        continue;
                    }
                    if (b.length() > 0) {
                        b.append('\n');
                    }
                    b.append(c.text);
                }
                sCues = b.toString();
                synchronized (sCueLog) {
                    sCueLog.append(group.presentationTimeUs).append('\t')
                            .append(sCues.replace('\n', '\u0001').replace('\t', ' ')).append('\n');
                }
            }

            @Override
            public void onVideoSizeChanged(VideoSize size) {
                layoutVideo();
            }

            @Override
            public void onAudioSessionIdChanged(int id) {
                sSession = id;
                applyNight();
            }

            @Override
            public void onPlayerError(PlaybackException e) {
                Throwable cause = e.getCause();
                sError = e.getErrorCodeName() + (cause != null ? ": " + cause.getMessage() : "");
            }

            @Override
            public void onTracksChanged(Tracks tracks) {
                sLastTracks = tracks;
                describeTracks(tracks);
            }
        });
        sPlayer.addAnalyticsListener(new AnalyticsListener() {
            @Override
            public void onVideoDecoderInitialized(AnalyticsListener.EventTime t, String name, long a, long b) {
                sDecoder = name;
            }
        });
        applyLanguages();
        sMain.post(NiteboxExo::poll);
        return sPlayer;
    }

    /** The state snapshot, refreshed ten times a second. */
    private static void poll() {
        ExoPlayer p = sPlayer;
        if (p == null) {
            return;
        }
        long dur = p.getDuration();
        int st = p.getPlaybackState();
        VideoSize vs = p.getVideoSize();
        Format vf = p.getVideoFormat();
        float fps = vf != null && vf.frameRate > 0 ? vf.frameRate : 0;
        int dropped = p.getVideoDecoderCounters() != null ? p.getVideoDecoderCounters().droppedBufferCount : 0;
        sState = p.getCurrentPosition() + "\t" + (dur == C.TIME_UNSET ? -1 : dur) + "\t" + p.getBufferedPosition()
                + "\t" + (p.getPlayWhenReady() ? 0 : 1) + "\t" + (st == Player.STATE_ENDED ? 1 : 0)
                + "\t" + (st == Player.STATE_BUFFERING ? 1 : 0) + "\t" + (st == Player.STATE_IDLE ? 1 : 0)
                + "\t" + vs.width + "\t" + vs.height + "\t" + fps + "\t" + dropped
                + "\t" + (vf != null && vf.codecs != null ? vf.codecs : (vf != null ? vf.sampleMimeType : ""));
        sMain.postDelayed(NiteboxExo::poll, 100);
    }

    private static void describeTracks(Tracks tracks) {
        sAudioIds.clear();
        sTextIds.clear();
        StringBuilder b = new StringBuilder();
        List<Tracks.Group> groups = tracks.getGroups();
        for (int g = 0; g < groups.size(); g++) {
            Tracks.Group group = groups.get(g);
            int type = group.getType();
            String kind;
            List<int[]> ids;
            if (type == C.TRACK_TYPE_AUDIO) {
                kind = "audio";
                ids = sAudioIds;
            } else if (type == C.TRACK_TYPE_TEXT) {
                kind = "sub";
                ids = sTextIds;
            } else if (type == C.TRACK_TYPE_VIDEO) {
                kind = "video";
                ids = null;
            } else {
                continue;
            }
            for (int i = 0; i < group.length; i++) {
                Format f = group.getTrackFormat(i);
                int id;
                if (ids != null) {
                    ids.add(new int[] {g, i});
                    id = ids.size();
                } else {
                    id = i + 1;
                }
                // Merged sources prefix ids ("1:nbsub:2"): find our tag.
                int external = 0;
                int at = f.id != null ? f.id.indexOf("nbsub:") : -1;
                if (at >= 0) {
                    try {
                        external = Integer.parseInt(f.id.substring(at + 6)) + 1;
                    } catch (NumberFormatException e) {
                        external = 1;
                    }
                }
                b.append(kind).append('\t').append(id)
                        .append('\t').append(clean(f.label))
                        .append('\t').append(clean(f.language))
                        .append('\t').append(clean(f.codecs != null ? f.codecs : f.sampleMimeType))
                        .append('\t').append(f.channelCount > 0 ? f.channelCount : 0)
                        .append('\t').append(group.isTrackSelected(i) && !(type == C.TRACK_TYPE_TEXT && sTextOff) ? 1 : 0)
                        .append('\t').append(external)
                        .append('\t').append((f.selectionFlags & C.SELECTION_FLAG_DEFAULT) != 0 ? 1 : 0)
                        .append('\t').append((f.selectionFlags & C.SELECTION_FLAG_FORCED) != 0 ? 1 : 0)
                        .append('\n');
            }
        }
        sTracks = b.toString();
    }

    private static String clean(String s) {
        return s == null ? "" : s.replace('\t', ' ').replace('\n', ' ');
    }

    private static MediaItem item() {
        return new MediaItem.Builder().setUri(Uri.parse(sUrl)).setSubtitleConfigurations(new ArrayList<>(sSubs)).build();
    }

    /** headers: "Name: value" lines. */
    public static void load(String url, String headers, double startSecs, boolean textOn) {
        post(() -> {
            sUrl = url;
            sSubs.clear();
            sCues = "";
            sError = "";
            sDecoder = "";
            sTracks = "";
            sTextOff = !textOn;
            Map<String, String> h = new HashMap<>();
            for (String line : headers.split("[\n,]")) {
                int c = line.indexOf(':');
                if (c > 0) {
                    h.put(line.substring(0, c).trim(), line.substring(c + 1).trim());
                }
            }
            if (!h.equals(sHeaders) && sPlayer != null) {
                sPlayer.release();
                sPlayer = null;
            }
            sHeaders = h;
            ExoPlayer p = player();
            p.setVideoSurfaceView(sView);
            p.setTrackSelectionParameters(p.getTrackSelectionParameters().buildUpon()
                    .clearOverrides()
                    .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, !textOn)
                    .build());
            p.setMediaItem(item(), (long) (Math.max(0, startSecs) * 1000));
            p.prepare();
            p.setPlayWhenReady(true);
        });
    }

    /** Add a subtitle file to the playing item (reloads it at the same spot). */
    public static void addSubtitle(String url, String title, String lang) {
        post(() -> {
            if (sPlayer == null || sUrl == null) {
                return;
            }
            String lower = url.toLowerCase();
            String mime = lower.contains(".vtt") ? MimeTypes.TEXT_VTT
                    : (lower.contains(".ass") || lower.contains(".ssa")) ? MimeTypes.TEXT_SSA
                    : MimeTypes.APPLICATION_SUBRIP;
            sSubs.add(new MediaItem.SubtitleConfiguration.Builder(Uri.parse(url))
                    .setId("nbsub:" + sSubs.size())
                    .setMimeType(mime)
                    .setLanguage(lang.isEmpty() ? null : lang)
                    .setLabel(title.isEmpty() ? null : title)
                    .build());
            long pos = sPlayer.getCurrentPosition();
            boolean play = sPlayer.getPlayWhenReady();
            sPlayer.setMediaItem(item(), pos);
            sPlayer.prepare();
            sPlayer.setPlayWhenReady(play);
        });
    }

    public static void stop() {
        post(() -> {
            sCues = "";
            sState = "";
            sTracks = "";
            if (sPlayer != null) {
                sPlayer.stop();
                sPlayer.clearMediaItems();
                sPlayer.clearVideoSurfaceView(sView);
            }
        });
    }

    /** Give the video layer back (to mpv). */
    public static void release() {
        post(() -> {
            sCues = "";
            sState = "";
            if (sDrc != null) {
                sDrc.release();
                sDrc = null;
            }
            sSession = C.AUDIO_SESSION_ID_UNSET;
            if (sPlayer != null) {
                sPlayer.release();
                sPlayer = null;
            }
            // mpv letterboxes on its own: give it the whole screen.
            layoutVideo();
        });
    }

    public static void setPaused(boolean paused) {
        post(() -> {
            if (sPlayer != null) {
                sPlayer.setPlayWhenReady(!paused);
            }
        });
    }

    public static void seekTo(double secs) {
        post(() -> {
            if (sPlayer != null) {
                sPlayer.seekTo((long) (Math.max(0, secs) * 1000));
            }
        });
    }

    public static void setVolume(float volume) {
        post(() -> {
            if (sPlayer != null) {
                sPlayer.setVolume(volume);
            }
        });
    }

    public static void setSpeed(float speed) {
        post(() -> {
            if (sPlayer != null) {
                sPlayer.setPlaybackParameters(new PlaybackParameters(speed));
            }
        });
    }

    /** Preferred languages, comma separated (mpv alang / slang). */
    public static void setLanguages(String audio, String text) {
        sAudioLangs = audio.isEmpty() ? new String[0] : audio.split(",");
        sTextLangs = text.isEmpty() ? new String[0] : text.split(",");
        post(NiteboxExo::applyLanguages);
    }

    private static void applyLanguages() {
        if (sPlayer == null) {
            return;
        }
        sPlayer.setTrackSelectionParameters(sPlayer.getTrackSelectionParameters().buildUpon()
                .setPreferredAudioLanguages(sAudioLangs)
                .setPreferredTextLanguages(sTextLangs)
                .build());
    }

    /** id 0: no track (text only). */
    public static void selectTrack(boolean audio, int id) {
        post(() -> {
            if (sPlayer == null) {
                return;
            }
            int type = audio ? C.TRACK_TYPE_AUDIO : C.TRACK_TYPE_TEXT;
            TrackSelectionParameters.Builder b = sPlayer.getTrackSelectionParameters().buildUpon();
            List<int[]> ids = audio ? sAudioIds : sTextIds;
            if (id <= 0 || id > ids.size()) {
                if (!audio) {
                    sTextOff = true;
                    sCues = "";
                    b.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true);
                }
            } else {
                int[] gi = ids.get(id - 1);
                Tracks.Group group = sLastTracks.getGroups().get(gi[0]);
                if (!audio) {
                    sTextOff = false;
                }
                b.setTrackTypeDisabled(type, false)
                        .setOverrideForType(new TrackSelectionOverride(group.getMediaTrackGroup(), gi[1]));
            }
            sPlayer.setTrackSelectionParameters(b.build());
        });
    }

    public static String state() {
        return sState;
    }

    public static String tracks() {
        return sTracks;
    }

    public static String cues() {
        return sCues;
    }

    public static String error() {
        return sError;
    }

    public static String decoder() {
        return sDecoder;
    }

    /** Cue changes since the last call (see sCueLog). */
    public static String cueLog() {
        synchronized (sCueLog) {
            String out = sCueLog.toString();
            sCueLog.setLength(0);
            return out;
        }
    }

    public static void setAudioFx(boolean night, boolean dialogue) {
        post(() -> {
            sNight = night;
            sDialogue = dialogue;
            applyNight();
        });
    }

    /** Main thread: (re)attach or drop the night mode compressor. */
    private static void applyNight() {
        if (sDrc != null) {
            sDrc.release();
            sDrc = null;
        }
        if ((!sNight && !sDialogue) || sSession == C.AUDIO_SESSION_ID_UNSET || sSession == 0) {
            return;
        }
        try {
            int channels = 8;
            DynamicsProcessing.Config cfg = new DynamicsProcessing.Config.Builder(
                    DynamicsProcessing.VARIANT_FAVOR_FREQUENCY_RESOLUTION, channels,
                    sDialogue, 4, sNight, 1, false, 0, true).build();
            DynamicsProcessing drc = new DynamicsProcessing(0, sSession, cfg);
            if (sDialogue) {
                // Speech EQ: less rumble and low-mid boom, more 1-4 kHz.
                drc.setPreEqBandAllChannelsTo(0, new DynamicsProcessing.EqBand(true, 120f, -6f));
                drc.setPreEqBandAllChannelsTo(1, new DynamicsProcessing.EqBand(true, 500f, -3f));
                drc.setPreEqBandAllChannelsTo(2, new DynamicsProcessing.EqBand(true, 4000f, 6f));
                drc.setPreEqBandAllChannelsTo(3, new DynamicsProcessing.EqBand(true, 20000f, 1f));
            }
            if (sNight) {
                // One full-range band: 4:1 above -30 dB, then lift the result
                // so quiet dialogue gets louder; the limiter catches peaks.
                drc.setMbcBandAllChannelsTo(0, new DynamicsProcessing.MbcBand(
                        true, 20000f, 5f, 200f, 4f, -30f, 6f, -90f, 1f, 0f, 9f));
            }
            drc.setLimiterAllChannelsTo(new DynamicsProcessing.Limiter(
                    true, true, 0, 1f, 60f, 10f, -2f, 0f));
            drc.setEnabled(true);
            sDrc = drc;
        } catch (Throwable t) {
            android.util.Log.w("Nitebox", "night mode", t);
        }
    }

    /** Keep the TV from dimming or starting its screensaver (both players). */
    public static void setKeepScreenOn(boolean on) {
        post(() -> {
            if (sActivity == null) {
                return;
            }
            if (on) {
                sActivity.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                sActivity.getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }

    static android.widget.Toast sExitToast;

    /** First Back on the home screen: "Press Back again to exit" (~2 s). */
    public static void showExitToast() {
        post(() -> {
            if (sActivity == null) {
                return;
            }
            if (sExitToast != null) {
                sExitToast.cancel();
            }
            sExitToast = android.widget.Toast.makeText(
                    sActivity, "Press Back again to exit", android.widget.Toast.LENGTH_SHORT);
            sExitToast.show();
        });
    }

    /** Hide the exit prompt (second Back, or the user moved on). */
    public static void hideExitToast() {
        post(() -> {
            if (sExitToast != null) {
                sExitToast.cancel();
                sExitToast = null;
            }
        });
    }

    /**
     * Hide the on-screen keyboard. Slint only hides it when a focused text
     * field loses focus; a field that is removed (a dialog closing) leaves
     * it up with nothing to close it.
     */
    public static void hideKeyboard() {
        post(() -> {
            if (sActivity == null) {
                return;
            }
            android.view.View decor = sActivity.getWindow().getDecorView();
            android.view.inputmethod.InputMethodManager imm =
                    (android.view.inputmethod.InputMethodManager) sActivity.getSystemService(
                            android.content.Context.INPUT_METHOD_SERVICE);
            if (imm != null) {
                imm.hideSoftInputFromWindow(decor.getWindowToken(), 0);
            }
            android.view.View focused = sActivity.getCurrentFocus();
            if (focused != null) {
                focused.clearFocus();
            }
        });
    }

    /**
     * Close the app for real (Back twice on the home screen, or a long time
     * in the background). The native side ends the process once the
     * activity is destroyed, so nothing stays in memory.
     */
    public static void finishApp() {
        post(() -> {
            if (sActivity != null) {
                if (sExitToast != null) {
                    sExitToast.cancel();
                    sExitToast = null;
                }
                sActivity.overridePendingTransition(0, 0);
                sActivity.finish();
            }
        });
    }

    /**
     * Android 8-9 (Fire TV): no MediaStore Downloads. Copy the APK to the
     * app's external files folder and open the installer on a file: URI.
     * Returns "" on success, else the error.
     */
    public static String installLegacy(String path) {
        try {
            Activity a = sActivity;
            if (a == null) {
                return "the app isn't ready yet";
            }
            java.io.File dir = a.getExternalFilesDir(null);
            if (dir == null) {
                dir = a.getExternalCacheDir();
            }
            if (dir == null) {
                return "no storage for the update";
            }
            java.io.File out = new java.io.File(dir, "nitebox-update.apk");
            try (java.io.InputStream in = new java.io.FileInputStream(path);
                    java.io.OutputStream os = new java.io.FileOutputStream(out)) {
                byte[] buf = new byte[1 << 16];
                int n;
                while ((n = in.read(buf)) > 0) {
                    os.write(buf, 0, n);
                }
            }
            out.setReadable(true, false);
            new java.io.File(path).delete();
            // file: URIs to other apps are blocked by StrictMode on 7+; the
            // package installer can read them, so lift that check.
            android.os.StrictMode.setVmPolicy(new android.os.StrictMode.VmPolicy.Builder().build());
            android.content.Intent i = new android.content.Intent(android.content.Intent.ACTION_VIEW);
            i.setDataAndType(Uri.fromFile(out), "application/vnd.android.package-archive");
            i.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK
                    | android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION);
            a.startActivity(i);
            return "";
        } catch (Throwable t) {
            return t.toString();
        }
    }

    // ---- Phones and tablets (the app's touch layout) ----------------------

    /** Screen orientation (ActivityInfo.SCREEN_ORIENTATION_*). */
    public static void setOrientation(int orientation) {
        post(() -> {
            if (sActivity != null && sActivity.getRequestedOrientation() != orientation) {
                sActivity.setRequestedOrientation(orientation);
            }
        });
    }

    /** Smallest screen width in dp (phones are under 600). */
    public static int smallestWidthDp() {
        Activity a = sActivity;
        return a == null ? 0 : a.getResources().getConfiguration().smallestScreenWidthDp;
    }

    /** This window's brightness, 0..1; the system's when it has none of its own. */
    public static float brightness() {
        Activity a = sActivity;
        if (a == null) {
            return 0.5f;
        }
        float b = a.getWindow().getAttributes().screenBrightness;
        if (b >= 0) {
            return b;
        }
        try {
            int sys = android.provider.Settings.System.getInt(
                    a.getContentResolver(), android.provider.Settings.System.SCREEN_BRIGHTNESS);
            return Math.max(0f, Math.min(1f, sys / 255f));
        } catch (Throwable t) {
            return 0.5f;
        }
    }

    /** Brightness for this window only, 0..1; below 0 gives it back to the system. */
    public static void setBrightness(float b) {
        post(() -> {
            if (sActivity == null) {
                return;
            }
            android.view.WindowManager.LayoutParams lp = sActivity.getWindow().getAttributes();
            lp.screenBrightness = b < 0 ? android.view.WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                    : Math.max(0.01f, Math.min(1f, b));
            sActivity.getWindow().setAttributes(lp);
        });
    }

    private static android.media.AudioManager audio() {
        Activity a = sActivity;
        return a == null ? null
                : (android.media.AudioManager) a.getSystemService(android.content.Context.AUDIO_SERVICE);
    }

    /** The phone's media volume, 0..1. */
    public static float mediaVolume() {
        android.media.AudioManager am = audio();
        if (am == null) {
            return 0.5f;
        }
        int max = am.getStreamMaxVolume(android.media.AudioManager.STREAM_MUSIC);
        return max <= 0 ? 0.5f : (float) am.getStreamVolume(android.media.AudioManager.STREAM_MUSIC) / max;
    }

    /** Set the phone's media volume, 0..1 (no system volume panel). */
    public static void setMediaVolume(float v) {
        android.media.AudioManager am = audio();
        if (am == null) {
            return;
        }
        int max = am.getStreamMaxVolume(android.media.AudioManager.STREAM_MUSIC);
        int step = Math.round(Math.max(0f, Math.min(1f, v)) * max);
        try {
            am.setStreamVolume(android.media.AudioManager.STREAM_MUSIC, step, 0);
        } catch (Throwable t) {
            android.util.Log.w("Nitebox", "volume", t);
        }
    }

    /** Picture-in-picture can be used (the device has it and allows it). */
    public static boolean pipSupported() {
        Activity a = sActivity;
        return a != null && a.getPackageManager().hasSystemFeature(
                android.content.pm.PackageManager.FEATURE_PICTURE_IN_PICTURE);
    }

    private static android.app.PictureInPictureParams pipParams(float aspect, boolean auto) {
        // Android allows 1:2.39 .. 2.39:1.
        float r = aspect > 0 ? Math.max(0.42f, Math.min(2.39f, aspect)) : 16f / 9f;
        android.app.PictureInPictureParams.Builder b = new android.app.PictureInPictureParams.Builder()
                .setAspectRatio(new android.util.Rational(Math.round(r * 1000), 1000));
        if (android.os.Build.VERSION.SDK_INT >= 31) {
            b.setAutoEnterEnabled(auto);
            b.setSeamlessResizeEnabled(true);
        }
        return b.build();
    }

    /** Shrink to a floating video window now. */
    public static void enterPip(float aspect) {
        post(() -> {
            if (sActivity == null) {
                return;
            }
            try {
                sActivity.enterPictureInPictureMode(pipParams(aspect, true));
            } catch (Throwable t) {
                android.util.Log.w("Nitebox", "pip", t);
            }
        });
    }

    /** Android 12+: go to the floating window by itself when the person leaves the app mid-video. */
    public static void setAutoPip(boolean on, float aspect) {
        post(() -> {
            if (sActivity == null || !pipSupported()) {
                return;
            }
            try {
                sActivity.setPictureInPictureParams(pipParams(aspect, on));
            } catch (Throwable t) {
                android.util.Log.w("Nitebox", "pip params", t);
            }
        });
    }

    /** The activity is in picture-in-picture right now. */
    public static boolean inPip() {
        Activity a = sActivity;
        return a != null && a.isInPictureInPictureMode();
    }

    // Background playback: a foreground service (PlaybackService, in the
    // APK's own classes.dex) keeps the app alive with a notification while
    // a video plays out of sight. Its Play / Pause button comes back here as
    // a broadcast; the app picks it up with takeToggle().
    static final String ACTION_TOGGLE = "io.github.howdydev.nitebox.TOGGLE";
    static final String SERVICE = "io.github.howdydev.nitebox.PlaybackService";
    static volatile boolean sToggle = false;
    static android.content.BroadcastReceiver sReceiver;
    static boolean sAskedNotify = false;

    private static android.content.Intent serviceIntent(Activity a) {
        android.content.Intent i = new android.content.Intent();
        i.setComponent(new android.content.ComponentName(a.getPackageName(), SERVICE));
        return i;
    }

    /** Show / update the playback notification and keep the app alive. */
    public static void startPlayback(String title, boolean paused) {
        post(() -> {
            Activity a = sActivity;
            if (a == null) {
                return;
            }
            try {
                if (sReceiver == null) {
                    sReceiver = new android.content.BroadcastReceiver() {
                        @Override
                        public void onReceive(android.content.Context c, android.content.Intent i) {
                            sToggle = true;
                        }
                    };
                    android.content.IntentFilter f = new android.content.IntentFilter(ACTION_TOGGLE);
                    if (android.os.Build.VERSION.SDK_INT >= 33) {
                        a.registerReceiver(sReceiver, f, 4 /* RECEIVER_NOT_EXPORTED */);
                    } else {
                        a.registerReceiver(sReceiver, f);
                    }
                }
                // Android 13+: the notification needs permission (asked once).
                if (android.os.Build.VERSION.SDK_INT >= 33 && !sAskedNotify
                        && a.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    sAskedNotify = true;
                    a.requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 7);
                }
                android.content.Intent i = serviceIntent(a);
                i.putExtra("title", title);
                i.putExtra("paused", paused);
                a.startForegroundService(i);
            } catch (Throwable t) {
                android.util.Log.w("Nitebox", "playback service", t);
            }
        });
    }

    /** Playback ended: drop the notification and let the app rest. */
    public static void stopPlayback() {
        post(() -> {
            Activity a = sActivity;
            if (a == null) {
                return;
            }
            try {
                a.stopService(serviceIntent(a));
            } catch (Throwable t) {
                android.util.Log.w("Nitebox", "playback service", t);
            }
        });
    }

    /** The notification's Play / Pause was pressed since the last call. */
    public static boolean takeToggle() {
        boolean t = sToggle;
        sToggle = false;
        return t;
    }
}
