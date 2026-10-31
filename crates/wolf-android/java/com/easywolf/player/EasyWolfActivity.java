// crates/wolf-android/java/com/easywolf/player/EasyWolfActivity.java
package com.easywolf.player;

import android.app.NativeActivity;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.StatFs;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.util.Log;

import java.util.ArrayList;
import java.util.Locale;

/**
 * The app's activity: a {@link NativeActivity} that also asks the system's file picker for a game
 * or a SoundFont and hands the result to the Rust side, which polls for it with JNI calls on this
 * object. What the pick is for decides what is accepted: a game is a folder, a {@code .zip} or a
 * {@code Data.wolf}, a SoundFont is a {@code .sf2}; the Rust side remembers the purpose it asked
 * for, and the answer does not carry it.
 *
 * The app holds no storage permission: the picker grants read access to the one folder or file
 * the player chooses, until the process ends. The grant is not made persistable, because an
 * import copies the game once.
 *
 * Top-level classes only (this one and {@link PickLauncher}): the SDK's d8 crashes on a class with
 * an inner or an anonymous class compiled by a recent JDK.
 */
public class EasyWolfActivity extends NativeActivity {
    private static final String TAG = "EasyWolf";
    private static final int REQUEST_FOLDER = 4101;
    private static final int REQUEST_FILE = 4102;
    private static final int REQUEST_SOUNDFONT = 4103;
    /** The most entries {@link #listTree} returns; a longer tree is a whole storage, not a game. */
    private static final int MAX_ENTRIES = 200000;

    /** The picker's answer not yet taken: {@code kind TAB uri TAB name}, else null. */
    private String picked;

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

    /** Runs on the UI thread, from {@link PickLauncher}. */
    void launchPicker(int request) {
        try {
            Intent intent;
            if (request == REQUEST_FOLDER) {
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
            } else {
                // Providers type a .sf2 as anything: the name is checked in the answer.
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
            }
            startActivityForResult(intent, request);
        } catch (Exception e) {
            Log.e(TAG, "the file picker did not open", e);
            setPicked("error", "", e.toString());
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQUEST_FOLDER && requestCode != REQUEST_FILE
                && requestCode != REQUEST_SOUNDFONT) {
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
            } else {
                accepted = lower.endsWith(".zip") || lower.equals("data.wolf");
            }
            setPicked(accepted ? "file" : "rejected", uri.toString(), name);
        }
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
        return detach(Uri.parse(uri));
    }

    /** A read-only descriptor for the file with {@code documentId} below the picked tree. */
    public int openTreeDocument(String treeUri, String documentId) {
        return detach(DocumentsContract.buildDocumentUriUsingTree(Uri.parse(treeUri), documentId));
    }

    private int detach(Uri uri) {
        try {
            ParcelFileDescriptor descriptor = getContentResolver().openFileDescriptor(uri, "r");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception e) {
            Log.e(TAG, "opening " + uri + " failed", e);
            return -1;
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
}
