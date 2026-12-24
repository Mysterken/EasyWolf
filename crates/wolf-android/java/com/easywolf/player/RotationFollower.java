package com.easywolf.player;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.database.ContentObserver;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;

/**
 * The blank app's screen orientation, which no single manifest value expresses: landscape while
 * the phone's auto-rotate is off, any way up (portrait included) while it is on, following the
 * switch while the app shows. It acts only when the manifest declares {@code userLandscape}, the
 * blank app's value; an APK packaged with a game declares another and keeps it.
 *
 * The manifest's value is what the system draws before the app runs, so it is the landscape of
 * the phone whose auto-rotate is off.
 */
final class RotationFollower extends ContentObserver {
    private static final String TAG = "EasyWolf";

    private final Activity activity;
    /** Whether this APK's orientation is the app's to choose. */
    private final boolean follows;

    RotationFollower(Activity activity) {
        super(new Handler(Looper.getMainLooper()));
        this.activity = activity;
        this.follows = declaredOrientation(activity)
                == ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE;
    }

    private static int declaredOrientation(Activity activity) {
        try {
            return activity.getPackageManager()
                    .getActivityInfo(activity.getComponentName(), 0).screenOrientation;
        } catch (PackageManager.NameNotFoundException e) {
            Log.w(TAG, "the declared orientation was not read: " + e);
            return ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED;
        }
    }

    /**
     * Requests the orientation the auto-rotate switch asks for now. A large screen or a split
     * screen may ignore the request; the app draws whatever shape it is given.
     */
    void apply() {
        if (!follows) {
            return;
        }
        boolean autoRotate = Settings.System.getInt(activity.getContentResolver(),
                Settings.System.ACCELEROMETER_ROTATION, 0) != 0;
        activity.setRequestedOrientation(autoRotate
                ? ActivityInfo.SCREEN_ORIENTATION_FULL_USER
                : ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
    }

    /** Follows the switch from now on, and applies what it says. */
    void start() {
        if (follows) {
            activity.getContentResolver().registerContentObserver(
                    Settings.System.getUriFor(Settings.System.ACCELEROMETER_ROTATION), false, this);
            apply();
        }
    }

    /** Stops following the switch. */
    void stop() {
        if (follows) {
            activity.getContentResolver().unregisterContentObserver(this);
        }
    }

    @Override
    public void onChange(boolean selfChange) {
        apply();
    }
}
