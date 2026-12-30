package com.easywolf.player;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Process;
import android.os.SystemClock;
import android.util.Log;

/**
 * The end of the process with its activity. The native side runs one event loop per process and
 * the main thread waits in {@code NativeActivity.onDestroy} for it, so a destroyed activity takes
 * the process with it: the native side ends it once it has saved, and this thread ends it after
 * {@link #LIMIT_MS} if that has not happened.
 */
final class ProcessEnd implements Runnable {
    private static final String TAG = "EasyWolf";
    private static final long LIMIT_MS = 1000L;
    private static final String PREFERENCES = "process_end";
    private static final String LAST_RESTART = "last_restart";

    @Override
    public void run() {
        SystemClock.sleep(LIMIT_MS);
        Log.w(TAG, "The app had not closed after " + LIMIT_MS + " ms: ending it");
        Process.killProcess(Process.myPid());
    }

    /** Call before {@code super.onDestroy()}: it starts the limit, and the app again if due. */
    static void begin(Activity activity) {
        boolean relaunch = activity.isChangingConfigurations();
        ActivityManager.RunningAppProcessInfo state = new ActivityManager.RunningAppProcessInfo();
        ActivityManager.getMyMemoryState(state);
        boolean shown = state.importance
                <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE;
        SharedPreferences preferences =
                activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        long now = SystemClock.elapsedRealtime();
        boolean restart = RestartRule.restarts(relaunch, activity.isFinishing(), shown, now,
                preferences.getLong(LAST_RESTART, 0L));
        Log.i(TAG, "Activity destroyed, relaunch " + relaunch + ", starting again " + restart);
        new Thread(new ProcessEnd(), "process-end").start();
        // Written through before the process ends, or a loop would not be seen.
        if (restart && preferences.edit().putLong(LAST_RESTART, now).commit()) {
            Intent again = activity.getPackageManager()
                    .getLaunchIntentForPackage(activity.getPackageName());
            again.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
            activity.startActivity(again);
        }
    }
}
