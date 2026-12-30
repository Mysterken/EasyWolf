package com.easywolf.player;

import android.app.NativeActivity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.content.ActivityNotFoundException;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.os.PowerManager;
import android.os.StatFs;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.provider.Settings;
import android.speech.tts.TextToSpeech;
import android.util.Log;

import java.io.File;
import java.util.ArrayList;
import java.util.Locale;
import java.util.TimeZone;

/**
 * The app's activity: a {@link NativeActivity} that also asks the system's file picker for a game
 * or a SoundFont (and the save-to dialog for a place to write a saves export) and hands the result to the Rust side, which polls for it with JNI calls on this
 * object. It also holds the system's text-to-speech, which the Rust side starts and stops
 * ({@link #speak}, {@link #cancelSpeech}). What the pick is for decides what is accepted: a game is a folder, a {@code .zip} or a
 * {@code Data.wolf}, a SoundFont is a {@code .sf2}; the Rust side remembers the purpose it asked
 * for, and the answer does not carry it.
 *
 * The app holds no storage permission: the picker grants read access to the one folder or file
 * the player chooses, until the process ends. The grant is not made persistable, because an
 * import copies the game once.
 *
 * Top-level classes only (this one, {@link PickLauncher}, {@link SettingsLauncher}, {@link ShareLauncher}, {@link UrlLauncher} and {@link RotationFollower}): the SDK's d8 crashes on a class with
 * an inner or an anonymous class compiled by a recent JDK.
 */
public class EasyWolfActivity extends NativeActivity implements TextToSpeech.OnInitListener {
    private static final String TAG = "EasyWolf";
    private static final int REQUEST_FOLDER = 4101;
    private static final int REQUEST_FILE = 4102;
    private static final int REQUEST_SOUNDFONT = 4103;
    private static final int REQUEST_CREATE = 4104;
    private static final int REQUEST_IMAGE = 4105;
    private static final int REQUEST_NOTIFICATIONS = 4106;
    /** The channel of the progress notifications of imports and removals. */
    private static final String CHANNEL_ID_JOBS = "easywolf_jobs";
    /** The longest the wake lock of a running job is held, should the job never release it. */
    private static final long WAKE_LOCK_TIMEOUT_MS = 15L * 60L * 1000L;
    /** The most bytes of the answer to the release request that are read. */
    private static final int MAX_RELEASE_BYTES = 262144;
    /** The most entries {@link #listTree} returns; a longer tree is a whole storage, not a game. */
    private static final int MAX_ENTRIES = 200000;

    /** The screen orientation, from the auto-rotate switch; see {@link RotationFollower}. */
    private RotationFollower rotation;

    /** The text-to-speech service has not answered yet. */
    private static final int SPEECH_STARTING = 0;
    private static final int SPEECH_READY = 1;
    /** The device has no text-to-speech, or the activity is ending. */
    private static final int SPEECH_UNAVAILABLE = 2;

    /** The activity is being destroyed; read from the native thread. */
    private volatile boolean ending;

    /** The system's text-to-speech; null before {@link #onCreate} and once shut down. */
    private TextToSpeech speech;
    private int speechState = SPEECH_STARTING;
    /** What to say once the service answers, the newest request only; else null. */
    private String waitingText;
    private float waitingRate;
    private float waitingVolume;
    private String waitingLanguage;

    /** Keeps the processor awake while a game is imported or removed; null when not held. */
    private PowerManager.WakeLock jobWakeLock;

    /** The picker's answer not yet taken: {@code kind TAB uri TAB name}, else null. */
    private String picked;

    /** The save-to dialog's answer not yet taken: {@code kind TAB uri TAB name}, else null. */
    private String created;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Before the window exists, so the app's first frame is the right way up.
        rotation = new RotationFollower(this);
        rotation.apply();
        super.onCreate(savedInstanceState);
        startSpeech();
        // A restored activity still holds the intent it was first started with: not a new tap.
        if (savedInstanceState == null) {
            readShortcut(getIntent());
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        readShortcut(intent);
    }

    @Override
    protected void onStart() {
        super.onStart();
        // Followed while the activity shows: in split screen it may show without the focus.
        rotation.start();
    }

    @Override
    protected void onResume() {
        super.onResume();
        rotation.apply();
    }

    @Override
    protected void onStop() {
        rotation.stop();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        // Set before super.onDestroy() wakes the native side, which then saves and closes.
        ending = true;
        ProcessEnd.begin(this);
        shutdownSpeech();
        super.onDestroy();
    }

    /** True once the activity is being destroyed. */
    public boolean isEnding() {
        return ending;
    }

    /** Called by the app when its screen changes between the launcher and a game. */
    public void setOrientationRule(int autoRotateOff, int autoRotateOn) {
        rotation.setRule(autoRotateOff, autoRotateOn);
    }

    private synchronized void startSpeech() {
        speech = new TextToSpeech(getApplicationContext(), this);
    }

    private synchronized void shutdownSpeech() {
        speechState = SPEECH_UNAVAILABLE;
        waitingText = null;
        if (speech != null) {
            speech.shutdown();
            speech = null;
        }
    }

    /**
     * The text-to-speech service's answer. A refusal can arrive from inside the constructor,
     * before {@link #speech} is set.
     */
    @Override
    public synchronized void onInit(int status) {
        if (status != TextToSpeech.SUCCESS) {
            Log.w(TAG, "No text-to-speech: status " + status);
            speechState = SPEECH_UNAVAILABLE;
            waitingText = null;
            return;
        }
        if (speech == null) {
            return;
        }
        speechState = SPEECH_READY;
        if (waitingText != null) {
            speakNow(waitingText, waitingRate, waitingVolume, waitingLanguage);
            waitingText = null;
        }
    }

    /**
     * Stops what is being spoken and starts {@code text}, without waiting for it: {@code rate}
     * a multiplier of the normal speed, {@code volume} from 0 to 1, {@code language} "ja",
     * "en" or null for the device's own. While the service is starting, the text is kept for
     * it. False when the device cannot speak.
     */
    public synchronized boolean speak(String text, float rate, float volume, String language) {
        if (speechState == SPEECH_STARTING) {
            waitingText = text;
            waitingRate = rate;
            waitingVolume = volume;
            waitingLanguage = language;
            return true;
        }
        return speechState == SPEECH_READY && speakNow(text, rate, volume, language);
    }

    /** Stops what is being spoken, and forgets what waits to be. */
    public synchronized void cancelSpeech() {
        waitingText = null;
        if (speechState == SPEECH_READY) {
            speech.stop();
        }
    }

    private boolean speakNow(String text, float rate, float volume, String language) {
        // Nothing to say still silences what came before it.
        if (text.trim().isEmpty()) {
            speech.stop();
            return true;
        }
        Locale locale = Locale.getDefault();
        if ("ja".equals(language)) {
            locale = Locale.JAPANESE;
        } else if ("en".equals(language)) {
            locale = Locale.ENGLISH;
        }
        // A language the engine lacks would leave it in the last one used.
        if (speech.setLanguage(locale) < TextToSpeech.LANG_AVAILABLE) {
            speech.setLanguage(Locale.getDefault());
        }
        speech.setSpeechRate(rate);
        Bundle parameters = new Bundle();
        parameters.putFloat(TextToSpeech.Engine.KEY_PARAM_VOLUME, volume);
        int longest = TextToSpeech.getMaxSpeechInputLength();
        if (text.length() > longest) {
            // Not between the two halves of a surrogate pair.
            if (Character.isHighSurrogate(text.charAt(longest - 1))) {
                longest--;
            }
            text = text.substring(0, longest);
        }
        return speech.speak(text, TextToSpeech.QUEUE_FLUSH, parameters, TAG)
                == TextToSpeech.SUCCESS;
    }

    /** Opens the picker on a game folder. */
    public void pickFolder() {
        runOnUiThread(new PickLauncher(this, REQUEST_FOLDER));
    }

    /** Opens the picker on a game's {@code .zip} or {@code Data.wolf}. */
    public void pickFile() {
        runOnUiThread(new PickLauncher(this, REQUEST_FILE));
    }

    /** Opens the picker on a SoundFont, a {@code .sf2} file. */
    public void pickSoundFont() {
        runOnUiThread(new PickLauncher(this, REQUEST_SOUNDFONT));
    }

    /** Opens the picker on an image for a game's icon: a {@code .png}, {@code .jpg} or {@code .ico}. */
    public void pickImage() {
        runOnUiThread(new PickLauncher(this, REQUEST_IMAGE));
    }

    /**
     * Opens {@code url} in the system's browser. The Rust side opens only pages of the project's
     * repository, and this only {@code https} links.
     */
    public void openUrl(String url) {
        if (url != null && url.startsWith("https://")) {
            runOnUiThread(new UrlLauncher(this, url));
        }
    }

    /** Runs on the UI thread, from {@link UrlLauncher}. */
    void launchUrl(String url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (Exception e) {
            Log.e(TAG, "the link did not open", e);
        }
    }

    /**
     * Offers {@code text} (the exported log) to the app the player picks in the system's share
     * sheet. Plain text only: no file is shared, so no storage permission or provider is needed.
     */
    public void shareText(String subject, String text) {
        if (text != null) {
            runOnUiThread(new ShareLauncher(this, subject, text));
        }
    }

    /** Runs on the UI thread, from {@link ShareLauncher}. */
    void launchShare(String subject, String text) {
        try {
            Intent send = new Intent(Intent.ACTION_SEND);
            send.setType("text/plain");
            send.putExtra(Intent.EXTRA_SUBJECT, subject);
            send.putExtra(Intent.EXTRA_TEXT, text);
            startActivity(Intent.createChooser(send, subject));
        } catch (Exception e) {
            Log.e(TAG, "the share sheet did not open", e);
        }
    }

    /** Whether this build may use the network, which the default build does not ask for. */
    public boolean canFetchRelease() {
        return checkSelfPermission("android.permission.INTERNET")
                == android.content.pm.PackageManager.PERMISSION_GRANTED;
    }

    /**
     * Asks the player once for the right to post notifications, which Android 13 (API 33) and
     * later make a runtime permission. A refusal is harmless: the system drops the notifications
     * and the job goes on.
     */
    public void ensureNotificationPermission() {
        if (Build.VERSION.SDK_INT >= 33) {
            try {
                if (checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                        != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    requestPermissions(
                            new String[] {"android.permission.POST_NOTIFICATIONS"},
                            REQUEST_NOTIFICATIONS);
                }
            } catch (Exception e) {
                Log.w(TAG, "the notification permission was not asked: " + e);
            }
        }
    }

    private void ensureNotificationChannel(String name, String description) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationManager manager =
                    (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (manager != null && manager.getNotificationChannel(CHANNEL_ID_JOBS) == null) {
                // Low importance: a progress bar in the status bar and the drawer, no sound.
                NotificationChannel channel = new NotificationChannel(
                        CHANNEL_ID_JOBS, name, NotificationManager.IMPORTANCE_LOW);
                channel.setDescription(description);
                // A finished "Added ..." notification lights the app icon's badge until the game
                // is started, so the player can tell a game is waiting.
                channel.setShowBadge(true);
                manager.createNotificationChannel(channel);
            }
        }
    }

    /**
     * Keeps the processor awake, for at most {@link #WAKE_LOCK_TIMEOUT_MS}, while a game is
     * extracted or deleted with the screen off. Does nothing if it is already held.
     */
    public synchronized void acquireWakeLock() {
        try {
            if (jobWakeLock == null) {
                PowerManager power = (PowerManager) getSystemService(Context.POWER_SERVICE);
                if (power != null) {
                    jobWakeLock = power.newWakeLock(
                            PowerManager.PARTIAL_WAKE_LOCK, "EasyWolf:JobWakeLock");
                    jobWakeLock.setReferenceCounted(false);
                    jobWakeLock.acquire(WAKE_LOCK_TIMEOUT_MS);
                }
            }
        } catch (Exception e) {
            Log.w(TAG, "the wake lock was not acquired: " + e);
            jobWakeLock = null;
        }
    }

    /** Lets the processor sleep again. Does nothing if the lock is not held. */
    public synchronized void releaseWakeLock() {
        try {
            if (jobWakeLock != null && jobWakeLock.isHeld()) {
                jobWakeLock.release();
            }
        } catch (Exception e) {
            Log.w(TAG, "the wake lock was not released: " + e);
        }
        jobWakeLock = null;
    }

    /**
     * Posts or updates the notification {@code id}. {@code max} above 0 shows a progress bar at
     * {@code progress} of {@code max}, 0 an indeterminate one with {@code ongoing} true and none
     * when it is false; an ongoing notification cannot be swiped away, a finished one can and
     * goes when tapped. {@code channelName} and {@code channelDescription} are what the system's
     * settings call these notifications.
     */
    public void showJobNotification(
            int id, String title, String status, int progress, int max, boolean ongoing,
            String channelName, String channelDescription) {
        try {
            ensureNotificationChannel(channelName, channelDescription);
            NotificationManager manager =
                    (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (manager == null) {
                return;
            }
            Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                    ? new Notification.Builder(this, CHANNEL_ID_JOBS)
                    : new Notification.Builder(this);
            int icon = getApplicationInfo().icon != 0
                    ? getApplicationInfo().icon
                    : android.R.drawable.stat_sys_download;
            builder.setSmallIcon(icon)
                    .setContentTitle(title)
                    .setContentText(status)
                    .setOngoing(ongoing)
                    // A finished notification goes when tapped; a running one stays.
                    .setAutoCancel(!ongoing)
                    .setOnlyAlertOnce(true);
            if (max > 0) {
                builder.setProgress(max, progress, false);
            } else if (ongoing) {
                builder.setProgress(0, 0, true);
            }
            // A tap brings the running launcher to the front (the activity is single-task).
            Intent intent = new Intent(this, EasyWolfActivity.class);
            intent.setAction(Intent.ACTION_MAIN);
            intent.addCategory(Intent.CATEGORY_LAUNCHER);
            intent.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                flags |= PendingIntent.FLAG_IMMUTABLE;
            }
            builder.setContentIntent(PendingIntent.getActivity(this, id, intent, flags));
            manager.notify(id, builder.build());
        } catch (Exception e) {
            // Also the SecurityException of API 33+ without the notification permission.
            Log.w(TAG, "the notification was not posted: " + e);
        }
    }

    /** Takes the notification {@code id} away. */
    public void cancelJobNotification(int id) {
        try {
            NotificationManager manager =
                    (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (manager != null) {
                manager.cancel(id);
            }
        } catch (Exception e) {
            Log.w(TAG, "the notification was not cancelled: " + e);
        }
    }

    /**
     * GitHub's answer to the request for the newest release of the project, as text, or null when
     * there is none: no network, no permission to use it, a status other than 200. Blocks for at
     * most the two time-outs, so the Rust side calls it from a thread of its own.
     */
    public String fetchLatestRelease(String address, String userAgent) {
        java.net.HttpURLConnection connection = null;
        try {
            if (address == null || !address.startsWith("https://api.github.com/")) {
                return null;
            }
            connection = (java.net.HttpURLConnection) new java.net.URL(address).openConnection();
            connection.setConnectTimeout(8000);
            connection.setReadTimeout(8000);
            connection.setRequestProperty("User-Agent", userAgent);
            connection.setRequestProperty("Accept", "application/vnd.github+json");
            if (connection.getResponseCode() != 200) {
                return null;
            }
            java.io.InputStream in = connection.getInputStream();
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int read;
            while ((read = in.read(buffer)) > 0 && out.size() <= MAX_RELEASE_BYTES) {
                out.write(buffer, 0, read);
            }
            return out.size() > MAX_RELEASE_BYTES ? null : out.toString("UTF-8");
        } catch (Exception e) {
            // Also the SecurityException of a build that holds no INTERNET permission.
            Log.w(TAG, "the latest release was not fetched: " + e);
            return null;
        } finally {
            if (connection != null) {
                connection.disconnect();
            }
        }
    }

    /**
     * Opens the system's save-to dialog for a new {@code .zip} document, named {@code
     * suggestedName} to begin with. The answer comes through {@link #takeCreated}; the player
     * chooses where it goes (Downloads, a cloud folder, a USB drive) and the app needs no
     * permission for it.
     */
    public void createZip(String suggestedName) {
        runOnUiThread(new PickLauncher(this, REQUEST_CREATE, suggestedName));
    }

    /** Runs on the UI thread, from {@link PickLauncher}; {@code name} is for the save-to dialog. */
    void launchPicker(int request, String name) {
        try {
            Intent intent;
            if (request == REQUEST_CREATE) {
                intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("application/zip");
                intent.putExtra(Intent.EXTRA_TITLE, name);
            } else if (request == REQUEST_FOLDER) {
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
            } else if (request == REQUEST_IMAGE) {
                // Providers type a .ico as anything: the name is checked in the answer.
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
            } else {
                // Providers type a .sf2 as anything: the name is checked in the answer.
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
            }
            startActivityForResult(intent, request);
        } catch (Exception e) {
            Log.e(TAG, "the file picker did not open", e);
            if (request == REQUEST_CREATE) {
                setCreated("error", "", e.toString());
            } else {
                setPicked("error", "", e.toString());
            }
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_CREATE) {
            Uri created = data == null ? null : data.getData();
            if (resultCode != RESULT_OK || created == null) {
                setCreated("cancelled", "", "");
            } else {
                setCreated("file", created.toString(), displayName(created));
            }
            return;
        }
        if (requestCode != REQUEST_FOLDER && requestCode != REQUEST_FILE
                && requestCode != REQUEST_SOUNDFONT && requestCode != REQUEST_IMAGE) {
            return;
        }
        Uri uri = data == null ? null : data.getData();
        if (resultCode != RESULT_OK || uri == null) {
            setPicked("cancelled", "", "");
        } else if (requestCode == REQUEST_FOLDER) {
            setPicked("folder", uri.toString(), treeName(uri));
        } else {
            String name = displayName(uri);
            String lower = name.toLowerCase(Locale.ROOT);
            boolean accepted;
            if (requestCode == REQUEST_SOUNDFONT) {
                accepted = lower.endsWith(".sf2");
            } else if (requestCode == REQUEST_IMAGE) {
                accepted = lower.endsWith(".png") || lower.endsWith(".jpg")
                        || lower.endsWith(".jpeg") || lower.endsWith(".ico");
            } else {
                accepted = lower.endsWith(".zip") || lower.endsWith(".7z")
                        || lower.endsWith(".rar") || lower.equals("data.wolf");
            }
            setPicked(accepted ? "file" : "rejected", uri.toString(), name);
        }
    }

    private synchronized void setCreated(String kind, String uri, String name) {
        created = kind + "\t" + uri + "\t" + name.replace('\t', ' ').replace('\n', ' ');
    }

    /**
     * The save-to dialog's answer once: {@code kind TAB uri TAB name}, where kind is {@code file}
     * (the document was created), {@code cancelled} or {@code error}; null while nothing new came.
     */
    public synchronized String takeCreated() {
        String answer = created;
        created = null;
        return answer;
    }

    private synchronized void setPicked(String kind, String uri, String name) {
        picked = kind + "\t" + uri + "\t" + name.replace('\t', ' ').replace('\n', ' ');
    }

    /**
     * The picker's answer once: {@code kind TAB uri TAB name}, where kind is {@code folder},
     * {@code file}, {@code rejected} (a file that is not what the pick was for: a game container
     * or a SoundFont), {@code cancelled} or {@code error}; null while nothing new came.
     */
    public synchronized String takePicked() {
        String answer = picked;
        picked = null;
        return answer;
    }

    /**
     * Every file below the picked folder {@code treeUri}, one per line: {@code relative path TAB
     * document id TAB size}, folders and all. Stops after {@link #MAX_ENTRIES} + 1 lines.
     * Returns null when the folder cannot be read.
     */
    public String listTree(String treeUri) {
        try {
            Uri tree = Uri.parse(treeUri);
            ContentResolver resolver = getContentResolver();
            String[] columns = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
            };
            ArrayList<String> folderIds = new ArrayList<String>();
            ArrayList<String> folderPaths = new ArrayList<String>();
            folderIds.add(DocumentsContract.getTreeDocumentId(tree));
            folderPaths.add("");
            StringBuilder lines = new StringBuilder();
            int count = 0;
            while (!folderIds.isEmpty() && count <= MAX_ENTRIES) {
                int last = folderIds.size() - 1;
                String parentId = folderIds.remove(last);
                String parentPath = folderPaths.remove(last);
                Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parentId);
                Cursor cursor = resolver.query(children, columns, null, null, null);
                if (cursor == null) {
                    continue;
                }
                try {
                    while (cursor.moveToNext() && count <= MAX_ENTRIES) {
                        String id = cursor.getString(0);
                        String name = cursor.getString(1);
                        if (id == null || name == null || id.indexOf('\t') >= 0
                                || id.indexOf('\n') >= 0) {
                            continue;
                        }
                        name = name.replace('\t', ' ').replace('\n', ' ').replace('/', ' ');
                        String path = parentPath + name;
                        if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cursor.getString(2))) {
                            folderIds.add(id);
                            folderPaths.add(path + "/");
                        } else {
                            long size = cursor.isNull(3) ? 0 : cursor.getLong(3);
                            lines.append(path).append('\t').append(id).append('\t').append(size)
                                    .append('\n');
                            count++;
                        }
                    }
                } finally {
                    cursor.close();
                }
            }
            return lines.toString();
        } catch (Exception e) {
            Log.e(TAG, "listing " + treeUri + " failed", e);
            return null;
        }
    }

    /** A read-only descriptor, owned by the caller, for the picked file {@code uri}; -1 on failure. */
    public int openDocument(String uri) {
        return detach(Uri.parse(uri), "r");
    }

    /**
     * A write-only descriptor, owned by the caller, for the document {@code uri} made by the
     * save-to dialog; the document is emptied first. -1 on failure.
     */
    public int openOutputDocument(String uri) {
        return detach(Uri.parse(uri), "wt");
    }

    /** How far the device's time zone is from UTC at {@code unixSeconds}, in seconds. */
    public int utcOffsetSeconds(long unixSeconds) {
        return TimeZone.getDefault().getOffset(unixSeconds * 1000L) / 1000;
    }

    /** A read-only descriptor for the file with {@code documentId} below the picked tree. */
    public int openTreeDocument(String treeUri, String documentId) {
        return detach(
                DocumentsContract.buildDocumentUriUsingTree(Uri.parse(treeUri), documentId), "r");
    }

    private int detach(Uri uri, String mode) {
        try {
            ParcelFileDescriptor descriptor = getContentResolver().openFileDescriptor(uri, mode);
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception e) {
            Log.e(TAG, "opening " + uri + " failed", e);
            return -1;
        }
    }

    /**
     * The external storage folder the system names ({@code /storage/emulated/0} on most devices),
     * asked and not guessed; the empty string when the system names none or the call fails.
     */
    public String externalStoragePath() {
        try {
            File storage = Environment.getExternalStorageDirectory();
            return storage == null ? "" : storage.getAbsolutePath();
        } catch (Exception e) {
            Log.e(TAG, "no external storage folder", e);
            return "";
        }
    }

    /**
     * Opens the system's page where the player allows this app to manage all files. The answer is
     * not returned: the Rust side asks the system again when the app is back in the foreground.
     */
    public void openAllFilesSettings() {
        runOnUiThread(new SettingsLauncher(this));
    }

    /**
     * Runs on the UI thread, from {@link SettingsLauncher}: the page of this app, else the general
     * list of apps (some devices have no page of their own); a device with neither is logged.
     */
    void launchAllFilesSettings() {
        if (Build.VERSION.SDK_INT < 30) {
            return;
        }
        try {
            Intent intent = new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION);
            intent.setData(Uri.parse("package:" + getPackageName()));
            startActivity(intent);
        } catch (ActivityNotFoundException e) {
            try {
                startActivity(new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
            } catch (Exception again) {
                Log.e(TAG, "no All files access page on this device", again);
            }
        } catch (Exception e) {
            Log.e(TAG, "the All files access page did not open", e);
        }
    }

    /** The bytes free for the app on the volume holding {@code path}; -1 when unknown. */
    public long freeBytes(String path) {
        try {
            return new StatFs(path).getAvailableBytes();
        } catch (Exception e) {
            return -1;
        }
    }

    private String treeName(Uri tree) {
        try {
            Uri document = DocumentsContract.buildDocumentUriUsingTree(
                    tree, DocumentsContract.getTreeDocumentId(tree));
            return displayName(document);
        } catch (Exception e) {
            return "";
        }
    }

    private String displayName(Uri uri) {
        Cursor cursor = null;
        try {
            cursor = getContentResolver().query(
                    uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null);
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
                return cursor.getString(0);
            }
        } catch (Exception e) {
            Log.e(TAG, "no name for " + uri, e);
        } finally {
            if (cursor != null) {
                cursor.close();
            }
        }
        return "";
    }

    // Home screen shortcuts (`HomeShortcuts`). The app polls what was asked and answered.

    private String shortcut;
    private SwitchQuestion question;
    private String switchAnswer;

    private synchronized void readShortcut(Intent intent) {
        String asked = HomeShortcuts.requested(intent);
        if (asked != null) {
            shortcut = asked;
        }
    }

    public synchronized String takeShortcut() {
        String asked = shortcut;
        shortcut = null;
        return asked;
    }

    public boolean canPinShortcuts() {
        return HomeShortcuts.canPin(this);
    }

    public boolean pinShortcut(String slug, String title, int[] pixels, int width, int height) {
        return HomeShortcuts.pin(this, slug, title, pixels, width, height);
    }

    public boolean refreshShortcut(
            String slug, String title, int[] pixels, int width, int height) {
        return HomeShortcuts.refresh(this, slug, title, pixels, width, height);
    }

    public void disableShortcut(String slug, String message) {
        HomeShortcuts.disable(this, slug, message);
    }

    public String pinnedShortcuts() {
        return HomeShortcuts.pinned(this);
    }

    public synchronized void askSwitchGame(String message, String leave, String stay) {
        dismissSwitchQuestion();
        question = new SwitchQuestion(this, message, leave, stay);
        runOnUiThread(question);
    }

    public synchronized void dismissSwitchQuestion() {
        switchAnswer = null;
        if (question != null) {
            question.drop();
            question = null;
        }
    }

    synchronized void answerSwitch(SwitchQuestion asked, boolean leave) {
        if (asked == question) {
            switchAnswer = leave ? "leave" : "stay";
            question = null;
        }
    }

    public synchronized String takeSwitchAnswer() {
        String answer = switchAnswer;
        switchAnswer = null;
        return answer;
    }

    public void showToast(String message) {
        runOnUiThread(new ToastLine(this, message));
    }

}
