package app.writerarchive.desktop;

import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInstaller;
import android.database.Cursor;
import android.graphics.Insets;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.util.Base64;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONArray;

public final class WorkshopActivity extends NativeActivity {
    private final Map<String, Uri> saveTargets = new HashMap<>();
    private final Set<Integer> createRequests = new HashSet<>();
    private SecureStore secrets;
    private volatile float[] contentInsets = new float[5];

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().setDecorFitsSystemWindows(false);
        getWindow().setStatusBarColor(Color.TRANSPARENT);
        getWindow().setNavigationBarColor(Color.TRANSPARENT);
        getWindow().setNavigationBarContrastEnforced(false);
        View content = findViewById(android.R.id.content);
        content.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View view, WindowInsets insets) {
                updateContentInsets(insets);
                return insets;
            }
        });
        content.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {
            @Override
            public void onLayoutChange(View view, int left, int top, int right, int bottom,
                    int oldLeft, int oldTop, int oldRight, int oldBottom) {
                updateContentInsets(view.getRootWindowInsets());
            }
        });
        content.requestApplyInsets();
        try {
            secrets = new SecureStore(getApplicationContext());
        } catch (Exception exception) {
            throw new IllegalStateException("Cannot initialize Android Keystore", exception);
        }
        Uri attached = getIntent() == null ? null : getIntent().getData();
        if (attached != null) {
            ArrayList<Uri> documents = new ArrayList<>();
            documents.add(attached);
            importDocuments(0, documents);
        }
    }

    private void updateContentInsets(WindowInsets insets) {
        if (insets == null) {
            return;
        }
        // NativeActivity's surface draws edge to edge, outside the Java content view.
        Insets covered = insets.getInsets(
            WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
        float density = getResources().getDisplayMetrics().density;
        contentInsets = new float[] {
            covered.left / density, covered.top / density,
            covered.right / density, covered.bottom / density,
            insets.isVisible(WindowInsets.Type.ime()) ? 1.0f : 0.0f,
        };
    }

    public float[] windowInsets() {
        return contentInsets;
    }

    public void setDarkSystemBars(final boolean dark) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                WindowInsetsController controller = getWindow().getInsetsController();
                if (controller != null) {
                    int lightBars = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                    controller.setSystemBarsAppearance(dark ? 0 : lightBars, lightBars);
                }
            }
        });
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        Uri attached = intent.getData();
        if (attached != null) {
            ArrayList<Uri> documents = new ArrayList<>();
            documents.add(attached);
            importDocuments(0, documents);
        }
    }

    public void pickDocuments(final int request, String[] mimeTypes, boolean multiple) {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(mimeTypes.length == 1 ? mimeTypes[0] : "*/*");
        intent.putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple);
        startActivityForResult(intent, request);
    }

    public void createDocument(int request, String mimeType, String name) {
        createRequests.add(request);
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(mimeType);
        intent.putExtra(Intent.EXTRA_TITLE, name);
        startActivityForResult(intent, request);
    }

    public void setKeepScreenOn(boolean enabled) {
        if (enabled) {
            getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    public String filesDirectory() {
        return getFilesDir().getAbsolutePath();
    }

    public String cacheDirectory() {
        return getCacheDir().getAbsolutePath();
    }

    public void writeSecret(String name, String value) throws Exception {
        secrets.write(name, value);
    }

    public String readSecret(String name) throws Exception {
        return secrets.read(name);
    }

    public void deleteSecret(String name) throws Exception {
        secrets.delete(name);
    }

    public void commitDocument(String path) throws Exception {
        Uri target = saveTargets.remove(path);
        if (target == null) throw new IllegalArgumentException("Unknown export target");
        File source = new File(path);
        try (InputStream input = new FileInputStream(source);
             OutputStream output = getContentResolver().openOutputStream(target, "wt")) {
            if (output == null) throw new IllegalStateException("Cannot open export target");
            copy(input, output);
        }
        if (!source.delete()) source.deleteOnExit();
    }

    public void installPackage(String path) throws Exception {
        File packageFile = new File(path);
        PackageInstaller installer = getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
            PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        int id = installer.createSession(params);
        PackageInstaller.Session session = installer.openSession(id);
        boolean committed = false;
        try {
            try (InputStream input = new FileInputStream(packageFile);
                 OutputStream output = session.openWrite("base.apk", 0, packageFile.length())) {
                copy(input, output);
                session.fsync(output);
            }
            Intent result = new Intent(this, WorkshopActivity.class);
            result.putExtra("updateSession", id);
            PendingIntent pending = PendingIntent.getActivity(
                this, id, result, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            session.commit(pending.getIntentSender());
            committed = true;
        } finally {
            session.close();
            if (!committed) installer.abandonSession(id);
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (result != RESULT_OK || data == null) {
            createRequests.remove(request);
            onFileResult(request, "[]", "");
            return;
        }
        if (createRequests.remove(request)) {
            String error = "";
            JSONArray paths = new JSONArray();
            try {
                Uri targetUri = data.getData();
                if (targetUri == null) throw new IllegalStateException("Missing export target");
                File target = new File(getCacheDir(), UUID.randomUUID().toString());
                if (!target.createNewFile()) throw new IllegalStateException("Cannot create export cache");
                saveTargets.put(target.getAbsolutePath(), targetUri);
                paths.put(target.getAbsolutePath());
            } catch (Exception exception) {
                error = exception.toString();
            }
            onFileResult(request, paths.toString(), error);
            return;
        }
        ArrayList<Uri> documents = new ArrayList<>();
        if (data.getData() != null) documents.add(data.getData());
        if (data.getClipData() != null) {
            for (int index = 0; index < data.getClipData().getItemCount(); index++) {
                documents.add(data.getClipData().getItemAt(index).getUri());
            }
        }
        importDocuments(request, documents);
    }

    private void importDocuments(final int request, final ArrayList<Uri> documents) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                ArrayList<String> paths = new ArrayList<>();
                String error = "";
                try {
                    for (Uri document : documents) {
                        String name = displayName(document);
                        String suffix = "";
                        int dot = name.lastIndexOf('.');
                        if (dot >= 0) suffix = name.substring(dot);
                        File target = new File(getCacheDir(), UUID.randomUUID() + suffix);
                        try (InputStream input = getContentResolver().openInputStream(document);
                             OutputStream output = new FileOutputStream(target)) {
                            if (input == null) throw new IllegalStateException("Cannot open selected document");
                            copy(input, output);
                        }
                        paths.add(target.getAbsolutePath());
                    }
                } catch (Exception exception) {
                    error = exception.toString();
                    paths.clear();
                }
                onFileResult(request, new JSONArray(paths).toString(), error);
            }
        }, "document-import").start();
    }

    private String displayName(Uri document) {
        try (Cursor cursor = getContentResolver().query(
            document, new String[] { OpenableColumns.DISPLAY_NAME }, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (column >= 0) return cursor.getString(column);
            }
        }
        return "document";
    }

    private static void copy(InputStream input, OutputStream output) throws Exception {
        byte[] buffer = new byte[128 * 1024];
        while (true) {
            int count = input.read(buffer);
            if (count < 0) break;
            output.write(buffer, 0, count);
        }
    }

    private native void onFileResult(int request, String pathsJson, String error);

    private static final class SecureStore {
        private static final String KEY = "connection-secrets";
        private final SharedPreferences values;
        private final SecretKey key;

        SecureStore(android.content.Context context) throws Exception {
            values = context.getSharedPreferences("connection-secrets", MODE_PRIVATE);
            KeyStore store = KeyStore.getInstance("AndroidKeyStore");
            store.load(null);
            if (store.containsAlias(KEY)) {
                key = store.getKey(KEY, null) instanceof SecretKey
                    ? (SecretKey) store.getKey(KEY, null) : null;
            } else {
                KeyGenerator generator = KeyGenerator.getInstance("AES", "AndroidKeyStore");
                generator.init(new android.security.keystore.KeyGenParameterSpec.Builder(
                    KEY,
                    android.security.keystore.KeyProperties.PURPOSE_ENCRYPT
                        | android.security.keystore.KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(android.security.keystore.KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(android.security.keystore.KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build());
                key = generator.generateKey();
            }
            if (key == null) throw new IllegalStateException("Android Keystore is unavailable");
        }

        void write(String name, String value) throws Exception {
            byte[] iv = new byte[12];
            new java.security.SecureRandom().nextBytes(iv);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key, new GCMParameterSpec(128, iv));
            byte[] encrypted = cipher.doFinal(value.getBytes(StandardCharsets.UTF_8));
            String payload = Base64.encodeToString(iv, Base64.NO_WRAP) + ":"
                + Base64.encodeToString(encrypted, Base64.NO_WRAP);
            if (!values.edit().putString(name, payload).commit()) {
                throw new IllegalStateException("Cannot save encrypted value");
            }
        }

        String read(String name) throws Exception {
            String payload = values.getString(name, "");
            if (payload == null || payload.isEmpty()) return "";
            String[] parts = payload.split(":", 2);
            if (parts.length != 2) throw new IllegalStateException("Invalid encrypted value");
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, key,
                new GCMParameterSpec(128, Base64.decode(parts[0], Base64.NO_WRAP)));
            return new String(cipher.doFinal(Base64.decode(parts[1], Base64.NO_WRAP)), StandardCharsets.UTF_8);
        }

        void delete(String name) {
            values.edit().remove(name).apply();
        }
    }
}
