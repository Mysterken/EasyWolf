package com.easywolf.player;

import android.content.Context;
import android.widget.Toast;

/** A short message over whatever the app shows. Run on the UI thread. */
final class ToastLine implements Runnable {
    private final Context context;
    private final String message;

    ToastLine(Context context, String message) {
        this.context = context;
        this.message = message;
    }

    @Override
    public void run() {
        Toast.makeText(context, message, Toast.LENGTH_LONG).show();
    }
}
