package com.easywolf.player;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.drawable.Icon;
import android.util.Log;
import java.util.Collections;
import java.util.List;

/**
 * The home screen shortcuts to games (Android's pinned shortcuts). A shortcut carries the library's
 * slug of its game and nothing else; the app decides whether that names a game.
 */
final class HomeShortcuts {
    private static final String TAG = "EasyWolf";
    private static final String ACTION = "com.easywolf.player.PLAY";
    private static final String EXTRA = "com.easywolf.player.GAME";
    private static final String PREFIX = "game:";
    private static final int MAX_SLUG = 255;
    private static final int MAX_LABEL = 60;
    private static final int ICON_SIDE = 192;

    private HomeShortcuts() {}

    /**
     * What a shortcut's intent asks for, or null when the intent is none. Any app can send one, so
     * what cannot be read comes back as an empty text, which names no game. An intent replayed from
     * the recent apps is not a tap.
     */
    static String requested(Intent intent) {
        if (intent == null || !ACTION.equals(intent.getAction())
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return null;
        }
        try {
            String slug = intent.getStringExtra(EXTRA);
            return slug == null || slug.length() > MAX_SLUG ? "" : slug;
        } catch (RuntimeException e) {
            Log.w(TAG, "a shortcut's intent was not read: " + e);
            return "";
        }
    }

    static boolean canPin(Context context) {
        try {
            ShortcutManager manager = context.getSystemService(ShortcutManager.class);
            return manager != null && manager.isRequestPinShortcutSupported();
        } catch (RuntimeException e) {
            Log.w(TAG, "shortcuts are not offered: " + e);
            return false;
        }
    }

    static boolean pin(Context context, String slug, String title, int[] pixels, int width,
            int height) {
        try {
            ShortcutManager manager = context.getSystemService(ShortcutManager.class);
            manager.enableShortcuts(Collections.singletonList(PREFIX + slug));
            return manager.requestPinShortcut(
                    build(context, slug, title, pixels, width, height), null);
        } catch (RuntimeException e) {
            Log.w(TAG, "the shortcut was not pinned: " + e);
            return false;
        }
    }

    static boolean refresh(Context context, String slug, String title, int[] pixels, int width,
            int height) {
        try {
            ShortcutManager manager = context.getSystemService(ShortcutManager.class);
            manager.enableShortcuts(Collections.singletonList(PREFIX + slug));
            return manager.updateShortcuts(Collections.singletonList(
                    build(context, slug, title, pixels, width, height)));
        } catch (RuntimeException e) {
            Log.w(TAG, "the shortcut was not updated: " + e);
            return false;
        }
    }

    static void disable(Context context, String slug, String message) {
        try {
            context.getSystemService(ShortcutManager.class)
                    .disableShortcuts(Collections.singletonList(PREFIX + slug), message);
        } catch (RuntimeException e) {
            Log.w(TAG, "the shortcut was not turned off: " + e);
        }
    }

    /** The slugs of the pinned shortcuts, one to a line. */
    static String pinned(Context context) {
        StringBuilder lines = new StringBuilder();
        try {
            ShortcutManager manager = context.getSystemService(ShortcutManager.class);
            List<ShortcutInfo> shortcuts = manager.getPinnedShortcuts();
            for (ShortcutInfo shortcut : shortcuts) {
                String id = shortcut.getId();
                if (id.startsWith(PREFIX)) {
                    lines.append(id.substring(PREFIX.length())).append('\n');
                }
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "the shortcuts were not listed: " + e);
        }
        return lines.toString();
    }

    private static ShortcutInfo build(Context context, String slug, String title, int[] pixels,
            int width, int height) {
        String name = title.trim().isEmpty() ? slug : title;
        // Flags of our own: a tap brings the running activity forward and never clears its task,
        // which would end a game without asking.
        Intent intent = new Intent(context, EasyWolfActivity.class)
                .setAction(ACTION)
                .putExtra(EXTRA, slug)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP
                        | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        return new ShortcutInfo.Builder(context, PREFIX + slug)
                .setShortLabel(shorten(name))
                .setLongLabel(name)
                .setIcon(icon(context, pixels, width, height))
                .setIntent(intent)
                .build();
    }

    private static String shorten(String title) {
        if (title.codePointCount(0, title.length()) <= MAX_LABEL) {
            return title;
        }
        return title.substring(0, title.offsetByCodePoints(0, MAX_LABEL));
    }

    /** The game's picture in a square, or the app's icon when it has none. */
    private static Icon icon(Context context, int[] pixels, int width, int height) {
        if (width <= 0 || height <= 0 || pixels.length != width * height) {
            return Icon.createWithResource(context, context.getApplicationInfo().icon);
        }
        Bitmap picture = Bitmap.createBitmap(pixels, width, height, Bitmap.Config.ARGB_8888);
        Bitmap square = Bitmap.createBitmap(ICON_SIDE, ICON_SIDE, Bitmap.Config.ARGB_8888);
        int longest = Math.max(width, height);
        int across = Math.max(1, width * ICON_SIDE / longest);
        int down = Math.max(1, height * ICON_SIDE / longest);
        int left = (ICON_SIDE - across) / 2;
        int top = (ICON_SIDE - down) / 2;
        // Small pixel art stays sharp when it grows; a larger picture is smoothed down.
        Paint paint = new Paint();
        paint.setFilterBitmap(longest > ICON_SIDE);
        new Canvas(square).drawBitmap(
                picture, null, new Rect(left, top, left + across, top + down), paint);
        return Icon.createWithBitmap(square);
    }
}
