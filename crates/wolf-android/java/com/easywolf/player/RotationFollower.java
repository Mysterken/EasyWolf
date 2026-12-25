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
 * The blank app's screen orientation, which no single manifest value expresses. The app says
 * which two orientations fit what its screen shows, one for the phone's auto-rotate off and one
 * for on ({@code app/orientation.rs} decides them); this picks between them, following the switch
 * while the app shows. It acts only when the manifest declares {@code fullUser}, the blank app's
 * value; an APK packaged with a game declares another and keeps it.
 *
 * The manifest's value is what the system draws before the app runs, and the launcher's: the way
 * the phone is held or locked.
 */
final class RotationFollower extends ContentObserver implements Runnable {
    private static final String TAG = "EasyWolf";

    private final Activity activity;
    /** Whether this APK's orientation is the app's to choose. */
    private final boolean follows;
    /** The orientation asked for while auto-rotate is off; the launcher's until told. */
    private volatile int whenOff = ActivityInfo.SCREEN_ORIENTATION_FULL_USER;
    /** The orientation asked for while auto-rotate is on. */
    private volatile int whenOn = ActivityInfo.SCREEN_ORIENTATION_FULL_USER;

    RotationFollower(Activity activity) {
        super(new Handler(Looper.getMainLooper()));
        this.activity = activity;
        this.follows = declaredOrientation(activity)
                == ActivityInfo.SCREEN_ORIENTATION_FULL_USER;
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

    /** Takes the two orientations of what the screen shows now; callable from any thread. */
    void setRule(int autoRotateOff, int autoRotateOn) {
        whenOff = autoRotateOff;
        whenOn = autoRotateOn;
        activity.runOnUiThread(this);
    }

    @Override
    public void run() {
        apply();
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
        activity.setRequestedOrientation(autoRotate ? whenOn : whenOff);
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
