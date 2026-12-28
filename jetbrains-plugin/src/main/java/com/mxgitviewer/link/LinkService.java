package com.mxgitviewer.link;

import com.intellij.openapi.Disposable;
import com.intellij.openapi.components.Service;
import com.intellij.openapi.diagnostic.Logger;
import com.intellij.openapi.editor.Document;
import com.intellij.openapi.fileEditor.FileDocumentManagerListener;
import com.intellij.openapi.progress.ProcessCanceledException;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.vcs.ProjectLevelVcsManager;
import com.intellij.openapi.vcs.VcsRoot;
import com.intellij.openapi.vcs.changes.ChangeList;
import com.intellij.openapi.vcs.changes.ChangeListListener;
import com.intellij.openapi.vcs.ex.LineStatusTracker;
import com.intellij.openapi.vcs.ex.LineStatusTrackerListener;
import com.intellij.openapi.vcs.ex.PartialLocalLineStatusTracker;
import com.intellij.openapi.vcs.impl.LineStatusTrackerManager;
import com.intellij.util.concurrency.AppExecutorUtil;
import com.intellij.util.messages.MessageBusConnection;
import org.jetbrains.annotations.NotNull;

import java.io.IOException;
import java.nio.file.ClosedWatchServiceException;
import java.nio.file.FileSystems;
import java.nio.file.Path;
import java.nio.file.StandardWatchEventKinds;
import java.nio.file.WatchKey;
import java.nio.file.WatchService;
import java.util.ArrayList;
import java.util.Collection;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/** Links the repositories of a project with MxGitViewer. */
@Service(Service.Level.PROJECT)
public final class LinkService implements Disposable {
    private static final Logger LOG = Logger.getInstance(LinkService.class);
    private static final int DELAY_MILLISECONDS = 60;

    private final Project project;
    private final ScheduledExecutorService executor =
        AppExecutorUtil.createBoundedScheduledExecutorService("MxGitViewer Link", 1);
    private final AtomicBoolean isScheduled = new AtomicBoolean();
    private volatile boolean isDisposed;
    private volatile WatchService watcher;

    // used from the executor only
    private final Map<Path, RepositoryLink> links = new HashMap<>();
    private final Map<Path, WatchKey> keys = new HashMap<>();

    private final FileChecks checks;

    public LinkService(@NotNull Project project) {
        this.project = project;
        this.checks = new FileChecks(project, this, this::schedule);
    }

    void start() {
        MessageBusConnection connection = project.getMessageBus().connect(this);
        connection.subscribe(ProjectLevelVcsManager.VCS_CONFIGURATION_CHANGED, this::findRepositories);
        connection.subscribe(ChangeListListener.TOPIC, new ListListener());
        connection.subscribe(FileDocumentManagerListener.TOPIC, new FileDocumentManagerListener() {
            @Override
            public void afterDocumentSaved(@NotNull Document document) {
                schedule();
            }
        });
        LineStatusTrackerManager trackers = LineStatusTrackerManager.getInstanceImpl(project);
        trackers.addTrackerListener(new LineStatusTrackerManager.Listener() {
            @Override
            public void onTrackerAdded(@NotNull LineStatusTracker<?> tracker) {
                follow(tracker);
            }

            @Override
            public void onTrackerBecomeValid(@NotNull LineStatusTracker<?> tracker) {
                schedule();
            }

            @Override
            public void onTrackerRemoved(@NotNull LineStatusTracker<?> tracker) {
                schedule();
            }
        }, this);
        trackers.getTrackers().forEach(this::follow);
        try {
            watcher = FileSystems.getDefault().newWatchService();
            Thread thread = new Thread(this::watch, "MxGitViewer Link watcher");
            thread.setDaemon(true);
            thread.start();
        } catch (IOException exception) {
            LOG.warn("Requests of MxGitViewer will wait for the next change", exception);
        }
        ProjectLevelVcsManager.getInstance(project).runAfterInitialization(this::findRepositories);
    }

    private void follow(LineStatusTracker<?> any) {
        PartialLocalLineStatusTracker tracker = RepositoryLink.partial(any);
        if (tracker != null) {
            tracker.addListener(new PartialLocalLineStatusTracker.Listener() {
                @Override
                public void onExcludedFromCommitChange(@NotNull PartialLocalLineStatusTracker changed) {
                    schedule();
                }

                @Override
                public void onChangeListMarkerChange(@NotNull PartialLocalLineStatusTracker changed) {
                    schedule();
                }
            }, this);
            tracker.addListener(new LineStatusTrackerListener() {
                @Override
                public void onRangesChanged() {
                    schedule();
                }
            }, this);
        }
        schedule();
    }

    private void findRepositories() {
        execute(() -> {
            List<Path> roots = new ArrayList<>();
            for (VcsRoot root : ProjectLevelVcsManager.getInstance(project).getAllVcsRoots()) {
                if (root.getVcs() != null && root.getVcs().getName().equals("Git")) {
                    roots.add(root.getPath().toNioPath());
                }
            }
            links.entrySet().removeIf(entry -> {
                if (roots.contains(entry.getKey())) return false;
                entry.getValue().close();
                return true;
            });
            for (Path root : roots) {
                if (links.containsKey(root)) continue;
                RepositoryLink link = RepositoryLink.locate(project, root, checks);
                if (link != null) {
                    links.put(root, link);
                }
            }
            update();
        }, 0);
    }

    /** Events come in bursts: one update answers all of them. */
    private void schedule() {
        if (!isScheduled.compareAndSet(false, true)) return;
        execute(() -> {
            isScheduled.set(false);
            update();
        }, DELAY_MILLISECONDS);
    }

    private void update() {
        for (RepositoryLink link : links.values()) {
            // before the update, so that no request is missed in between
            watch(link.watched());
            try {
                link.update();
            } catch (IOException exception) {
                LOG.warn("Cannot reach MxGitViewer about " + link.root(), exception);
            }
        }
        List<Path> watched = links.values().stream().map(RepositoryLink::watched).toList();
        keys.entrySet().removeIf(entry -> {
            if (watched.contains(entry.getKey())) return false;
            entry.getValue().cancel();
            return true;
        });
    }

    private void watch(Path directory) {
        WatchKey key = keys.get(directory);
        if (watcher == null || key != null && key.isValid()) return;
        try {
            keys.put(directory, directory.register(watcher, StandardWatchEventKinds.ENTRY_CREATE));
        } catch (IOException | ClosedWatchServiceException exception) {
            LOG.debug(exception);
        }
    }

    private void watch() {
        try {
            while (true) {
                WatchKey key = watcher.take();
                key.pollEvents();
                key.reset();
                schedule();
            }
        } catch (InterruptedException | ClosedWatchServiceException exception) {
            // the project is closed
        }
    }

    private void execute(Runnable action, int delay) {
        if (isDisposed) return;
        executor.schedule(() -> {
            if (isDisposed || project.isDisposed()) return;
            try {
                action.run();
            } catch (ProcessCanceledException exception) {
                schedule();
            } catch (Throwable exception) {
                LOG.error(exception);
            }
        }, delay, TimeUnit.MILLISECONDS);
    }

    @Override
    public void dispose() {
        isDisposed = true;
        executor.execute(() -> {
            links.values().forEach(RepositoryLink::close);
            try {
                if (watcher != null) {
                    watcher.close();
                }
            } catch (IOException exception) {
                LOG.warn(exception);
            }
        });
        executor.shutdown();
    }

    private final class ListListener implements ChangeListListener {
        @Override
        public void changeListUpdateDone() {
            schedule();
        }

        @Override
        public void changeListAdded(ChangeList list) {
            schedule();
        }

        @Override
        public void changeListRemoved(ChangeList list) {
            schedule();
        }

        @Override
        public void changeListRenamed(ChangeList list, String oldName) {
            schedule();
        }

        @Override
        public void changeListCommentChanged(ChangeList list, String oldComment) {
            schedule();
        }

        @Override
        public void defaultListChanged(ChangeList oldDefault, ChangeList newDefault) {
            schedule();
        }

        @Override
        public void changesMoved(Collection<? extends com.intellij.openapi.vcs.changes.Change> changes, ChangeList from, ChangeList to) {
            schedule();
        }
    }
}
