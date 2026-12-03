package io.github.notterox.kitap;

import android.app.NativeActivity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * The app is Rust (libkitap_reader.so, run by NativeActivity). This adds what
 * needs Java: the system's document picker and "Open with". Either way the
 * book is copied into the app's Books folder, since the reader opens files by
 * path, and Rust is told to open the copy.
 */
public class KitapActivity extends NativeActivity {
    static {
        // Loaded here as well (NativeActivity loads it too) so that the
        // native method below binds to it.
        System.loadLibrary("kitap_reader");
    }

    private static final String TAG = "kitap";
    private static final int PICK_BOOK = 1;
    private static final String[] MIME_TYPES = {
        "application/epub+zip", "application/pdf", "image/vnd.djvu", "image/x-djvu",
        "application/x-fictionbook+xml", "application/x-fictionbook", "application/x-mobipocket-ebook",
        "text/plain",
        // Providers often don't know DjVu, FB2 or MOBI.
        "application/octet-stream",
    };

    /** A book is ready in the Books folder: Rust opens it. */
    private static native void nativeOpened(String path);

    /** What the system bars, a display cutout and the on-screen keyboard cover, in pixels. */
    private static native void nativeInsets(int left, int top, int right, int bottom);

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        // Draw under the system bars on every Android version (15+ does so
        // anyway) and tell Rust what they cover; it keeps its UI clear of them.
        View decor = getWindow().getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        } else {
            decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        decor.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets i = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                nativeInsets(i.left, i.top, i.right, i.bottom);
            } else {
                nativeInsets(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                        insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            }
            return v.onApplyWindowInsets(insets);
        });
        // Only a fresh start: after a restore the intent was already handled.
        if (state == null) {
            handle(getIntent());
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handle(intent);
    }

    /** Called from Rust (the library's + button): the system's document picker. */
    public void pickBook() {
        runOnUiThread(() -> {
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType("*/*");
            i.putExtra(Intent.EXTRA_MIME_TYPES, MIME_TYPES);
            startActivityForResult(i, PICK_BOOK);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK_BOOK && result == RESULT_OK && data != null && data.getData() != null) {
            importBook(data.getData());
        }
    }

    private void handle(Intent intent) {
        if (intent != null && Intent.ACTION_VIEW.equals(intent.getAction()) && intent.getData() != null) {
            importBook(intent.getData());
        }
    }

    /** Copies the document into Books (off the UI thread), then tells Rust. */
    private void importBook(Uri uri) {
        new Thread(() -> {
            try {
                File dir = new File(getExternalFilesDir(null), "Books");
                if (!dir.isDirectory() && !dir.mkdirs()) {
                    throw new java.io.IOException("cannot create " + dir);
                }
                File out = target(dir, displayName(uri), size(uri));
                if (!out.exists()) {
                    File part = new File(dir, out.getName() + ".part");
                    try (InputStream in = getContentResolver().openInputStream(uri);
                         OutputStream os = new FileOutputStream(part)) {
                        if (in == null) {
                            throw new java.io.IOException("cannot read " + uri);
                        }
                        byte[] buf = new byte[1 << 16];
                        for (int n; (n = in.read(buf)) > 0; ) {
                            os.write(buf, 0, n);
                        }
                    }
                    if (!part.renameTo(out)) {
                        throw new java.io.IOException("cannot rename " + part);
                    }
                }
                nativeOpened(out.getAbsolutePath());
            } catch (Exception e) {
                Log.w(TAG, "cannot import " + uri, e);
            }
        }).start();
    }

    /** The file to copy to: the same name, unless a different file has it (then "name (2).ext"). */
    private static File target(File dir, String name, long size) {
        File f = new File(dir, name);
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        for (int k = 2; f.exists() && (size < 0 || f.length() != size); k++) {
            f = new File(dir, stem + " (" + k + ")" + ext);
        }
        return f;
    }

    private String displayName(Uri uri) {
        String name = null;
        try (Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                name = c.getString(0);
            }
        } catch (Exception ignored) {
        }
        if (name == null || name.isEmpty()) {
            name = uri.getLastPathSegment();
        }
        if (name == null || name.isEmpty()) {
            name = "book";
        }
        return name.replace('/', '_').replace('\\', '_');
    }

    private long size(Uri uri) {
        try (Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.SIZE}, null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) {
                return c.getLong(0);
            }
        } catch (Exception ignored) {
        }
        return -1;
    }
}
