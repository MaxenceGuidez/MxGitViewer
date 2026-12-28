package com.mxgitviewer.link;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.intellij.openapi.application.ApplicationInfo;
import com.intellij.openapi.application.ApplicationManager;
import com.intellij.openapi.application.ModalityState;
import com.intellij.openapi.application.ReadAction;
import com.intellij.openapi.diagnostic.Logger;
import com.intellij.openapi.editor.Document;
import com.intellij.openapi.fileEditor.FileDocumentManager;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.util.Computable;
import com.intellij.openapi.vcs.FilePath;
import com.intellij.openapi.vcs.changes.Change;
import com.intellij.openapi.vcs.changes.ChangeListManager;
import com.intellij.openapi.vcs.changes.ChangeListManagerEx;
import com.intellij.openapi.vcs.changes.LocalChangeList;
import com.intellij.openapi.vcs.changes.VcsDirtyScopeManager;
import com.intellij.openapi.vcs.ex.LineStatusTracker;
import com.intellij.openapi.vcs.ex.PartialLocalLineStatusTracker;
import com.intellij.openapi.vcs.impl.LineStatusTrackerManager;
import com.intellij.openapi.vfs.LocalFileSystem;
import com.intellij.openapi.vfs.VirtualFile;
import com.intellij.util.ui.ThreeStateCheckBox;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

import java.io.IOException;
import java.nio.channels.FileChannel;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.nio.file.StandardOpenOption;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.stream.Stream;

/** Files exchanged with MxGitViewer about one repository. Used from a single thread. */
final class RepositoryLink {
    private static final Logger LOG = Logger.getInstance(RepositoryLink.class);
    private static final int TRACKER_TIMEOUT_SECONDS = 10;

    private final Project project;
    private final Path root;
    private final Path gitDirectory;
    private final Path directory;
    private final ListEdits edits;
    private final FileChecks checks;
    private final Map<String, Protocol.Lines> lines = new HashMap<>();
    private @Nullable FileChannel lock;
    private @Nullable String written;

    private RepositoryLink(Project project, Path root, Path gitDirectory, FileChecks checks) {
        this.project = project;
        this.root = root;
        this.gitDirectory = gitDirectory;
        this.directory = gitDirectory.resolve("mx-git-viewer").resolve("ide");
        this.edits = new ListEdits(project, root);
        this.checks = checks;
    }

    static @Nullable RepositoryLink locate(@NotNull Project project, @NotNull Path root, @NotNull FileChecks checks) {
        try {
            Path git = root.resolve(".git");
            if (Files.isRegularFile(git)) {
                // linked working tree or submodule
                String target = Files.readString(git).strip();
                if (!target.startsWith("gitdir:")) return null;
                git = root.resolve(target.substring("gitdir:".length()).strip()).normalize();
            }
            return Files.isDirectory(git) ? new RepositoryLink(project, root, git, checks) : null;
        } catch (IOException exception) {
            LOG.warn(exception);
            return null;
        }
    }

    @NotNull Path root() {
        return root;
    }

    /** Directory whose events matter now: the one of the requests once MxGitViewer made it. */
    @NotNull Path watched() {
        return Files.isDirectory(requests()) ? requests() : gitDirectory;
    }

    private Path requests() {
        return directory.resolve("requests");
    }

    private Path state() {
        return directory.resolve("state.json");
    }

    /** False when MxGitViewer never opened the repository, or when another IDE answers for it. */
    private boolean open() throws IOException {
        if (!Files.isDirectory(requests())) {
            close();
            return false;
        }
        if (lock != null && Files.exists(directory.resolve("lock"))) return true;
        close();
        FileChannel channel =
            FileChannel.open(directory.resolve("lock"), StandardOpenOption.CREATE, StandardOpenOption.WRITE);
        if (channel.tryLock() == null) {
            channel.close();
            return false;
        }
        lock = channel;
        return true;
    }

    void close() {
        written = null;
        if (lock == null) return;
        try {
            Files.deleteIfExists(state());
            lock.close();
        } catch (IOException exception) {
            LOG.warn(exception);
        }
        lock = null;
    }

    /** Applies the requests, then writes down what the IDE has. */
    void update() throws IOException {
        if (!open()) return;
        List<Path> requests = waitingRequests();
        for (Path file : requests) {
            try {
                apply(Protocol.Request.read(JsonParser.parseString(Files.readString(file)).getAsJsonObject()));
            } catch (IOException exception) {
                throw exception;
            } catch (Exception exception) {
                LOG.warn("Cannot apply " + file, exception);
            }
        }
        Map<FilePath, ThreeStateCheckBox.State> checked = onInterfaceThread(checks::read);
        String state = ReadAction.computeBlocking(() -> describe(checked));
        if (!state.equals(written)) {
            Path temporary = directory.resolve("state.tmp");
            Files.writeString(temporary, state);
            Files.move(temporary, state(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            written = state;
        }
        // MxGitViewer takes a request that is gone for a request that the state shows
        for (Path file : requests) {
            Files.deleteIfExists(file);
        }
    }

    private List<Path> waitingRequests() throws IOException {
        try (Stream<Path> files = Files.list(requests())) {
            return files.filter(file -> file.toString().endsWith(".json")).sorted().toList();
        }
    }

    private void apply(Protocol.Request request) throws Exception {
        findNewChanges(request);
        for (Protocol.Edit edit : request.edits()) {
            edits.apply(edit);
        }
        for (Protocol.FileLines file : request.lines()) {
            pick(file);
        }
    }

    /** The IDE only notices files edited elsewhere when its window is activated. */
    private void findNewChanges(Protocol.Request request) {
        Set<String> paths = new HashSet<>();
        for (Protocol.Edit edit : request.edits()) {
            if (edit instanceof Protocol.Edit.Move(Protocol.Change change, String ignored) && edits.find(change) == null) {
                Stream.of(change.before(), change.after()).filter(path -> path != null).forEach(paths::add);
            }
        }
        for (Protocol.FileLines file : request.lines()) {
            if (file.lines() instanceof Protocol.Lines.Except || !checks.isKnown(edits.pathOf(file.path()))) {
                paths.add(file.path());
            }
        }
        if (paths.isEmpty()) return;
        List<FilePath> files = new ArrayList<>();
        for (String path : paths) {
            LocalFileSystem.getInstance().refreshAndFindFileByNioFile(root.resolve(path));
            files.add(edits.pathOf(path));
        }
        VcsDirtyScopeManager.getInstance(project).filePathsDirty(files, null);
        ChangeListManagerEx.getInstanceEx(project).waitForUpdate();
    }

    private void pick(Protocol.FileLines file) throws Exception {
        boolean isWhole = file.lines() instanceof Protocol.Lines.Whole;
        boolean isChecked = onInterfaceThread(() -> {
            if (project.isDisposed() || !checks.isAvailable()) return false;
            checks.check(edits.pathOf(file.path()), file.lines() != Protocol.Lines.Whole.NONE);
            return true;
        });
        if (isWhole && isChecked) return;
        VirtualFile virtual = LocalFileSystem.getInstance().findFileByNioFile(root.resolve(file.path()));
        if (virtual == null) return;
        LineStatusTrackerManager manager = LineStatusTrackerManager.getInstanceImpl(project);
        Object requester = new Object();
        CompletableFuture<Void> done = new CompletableFuture<>();
        // a whole file does not need a tracker: the IDE commits it whole anyway
        boolean isPartial = file.lines() instanceof Protocol.Lines.Except;
        Document document = onInterfaceThread(() -> {
            if (!isPartial) return FileDocumentManager.getInstance().getCachedDocument(virtual);
            Document opened = FileDocumentManager.getInstance().getDocument(virtual);
            if (opened != null) {
                manager.requestTrackerFor(opened, requester);
            }
            return opened;
        });
        if (document == null) return;
        manager.invokeAfterUpdate(() -> ApplicationManager.getApplication().invokeLater(() -> {
            if (!project.isDisposed() && partial(manager.getLineStatusTracker(document)) instanceof PartialLocalLineStatusTracker tracker) {
                LinePicks.write(tracker, file.lines());
            }
            done.complete(null);
        }, ModalityState.any()));
        try {
            done.get(TRACKER_TIMEOUT_SECONDS, TimeUnit.SECONDS);
        } finally {
            if (isPartial) {
                // the IDE keeps the tracker by itself as long as lines are left out
                onInterfaceThread(() -> {
                    if (!project.isDisposed()) {
                        manager.releaseTrackerFor(document, requester);
                    }
                    return null;
                });
            }
        }
    }

    private static <T> T onInterfaceThread(Computable<T> action) {
        CompletableFuture<T> result = new CompletableFuture<>();
        ApplicationManager.getApplication().invokeAndWait(() -> result.complete(action.compute()), ModalityState.any());
        return result.getNow(null);
    }

    static @Nullable PartialLocalLineStatusTracker partial(@Nullable LineStatusTracker<?> tracker) {
        return tracker instanceof PartialLocalLineStatusTracker partial ? partial : null;
    }

    private String describe(@Nullable Map<FilePath, ThreeStateCheckBox.State> checked) {
        ChangeListManager manager = ChangeListManager.getInstance(project);
        JsonArray lists = new JsonArray();
        for (LocalChangeList list : manager.getChangeLists()) {
            JsonObject json = new JsonObject();
            json.addProperty("id", list.getId());
            json.addProperty("name", list.getName());
            json.addProperty("comment", list.getComment());
            json.addProperty("is_active", list.isDefault());
            JsonArray changes = new JsonArray();
            for (Change change : list.getChanges()) {
                Protocol.Change relative = relativize(change);
                if (relative != null) {
                    changes.add(relative.write());
                }
            }
            json.add("changes", changes);
            lists.add(json);
        }
        JsonObject state = new JsonObject();
        state.addProperty("version", Protocol.VERSION);
        state.addProperty("ide", ApplicationInfo.getInstance().getVersionName());
        state.add("lists", lists);
        state.addProperty("has_files", checked != null);
        state.add("lines", describeLines(manager.getDefaultChangeList().getId(), checked));
        return state.toString();
    }

    private JsonArray describeLines(String activeList, @Nullable Map<FilePath, ThreeStateCheckBox.State> checked) {
        Set<String> tracked = new HashSet<>();
        for (LineStatusTracker<?> any : LineStatusTrackerManager.getInstanceImpl(project).getTrackers()) {
            PartialLocalLineStatusTracker tracker = partial(any);
            if (tracker == null) continue;
            String path = relativize(tracker.getVirtualFile().getPath());
            if (path == null) continue;
            tracked.add(path);
            Protocol.Lines picked = LinePicks.read(tracker, checked == null ? activeList : null);
            // MxGitViewer reads the file on the disk: numbers wait until it is saved
            boolean isWaiting = picked instanceof Protocol.Lines.Except
                && FileDocumentManager.getInstance().isDocumentUnsaved(tracker.getDocument());
            if (picked != null && !isWaiting) {
                lines.put(path, picked);
            }
        }
        lines.keySet().retainAll(tracked);
        Map<String, Protocol.Lines> picks = checked == null ? lines : mergePicks(checked);
        JsonArray files = new JsonArray();
        picks.entrySet().stream().sorted(Map.Entry.comparingByKey())
            .forEach(entry -> files.add(new Protocol.FileLines(entry.getKey(), entry.getValue()).write()));
        return files;
    }

    /** Whole files as the commit window has them, and the lines of the others. */
    private Map<String, Protocol.Lines> mergePicks(Map<FilePath, ThreeStateCheckBox.State> checked) {
        Map<String, Protocol.Lines> picks = new HashMap<>();
        checked.forEach((file, state) -> {
            String path = relativize(file.getPath());
            if (path == null) return;
            // the commit window learns later than the tracker which lines are picked
            Protocol.Lines picked = lines.get(path);
            if (picked != null) {
                picks.put(path, picked);
            } else if (state != ThreeStateCheckBox.State.DONT_CARE) {
                picks.put(path, state == ThreeStateCheckBox.State.SELECTED ? Protocol.Lines.Whole.ALL : Protocol.Lines.Whole.NONE);
            }
        });
        return picks;
    }

    private @Nullable Protocol.Change relativize(Change change) {
        String before = change.getBeforeRevision() == null ? null : relativize(change.getBeforeRevision().getFile().getPath());
        String after = change.getAfterRevision() == null ? null : relativize(change.getAfterRevision().getFile().getPath());
        return before == null && after == null ? null : new Protocol.Change(before, after);
    }

    private @Nullable String relativize(String path) {
        Path file = Path.of(path);
        return file.startsWith(root) ? root.relativize(file).toString().replace('\\', '/') : null;
    }
}
