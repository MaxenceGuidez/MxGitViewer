package com.mxgitviewer.link;

import com.intellij.openapi.Disposable;
import com.intellij.openapi.diagnostic.Logger;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.util.Disposer;
import com.intellij.openapi.vcs.FilePath;
import com.intellij.openapi.vcs.changes.Change;
import com.intellij.openapi.vcs.changes.ChangeListManager;
import com.intellij.openapi.vcs.changes.ChangesUtil;
import com.intellij.openapi.vcs.changes.ChangesViewWorkflowManager;
import com.intellij.openapi.vcs.changes.InclusionListener;
import com.intellij.openapi.vcs.changes.InclusionModel;
import com.intellij.openapi.vcs.changes.LocalChangeList;
import com.intellij.util.ui.ThreeStateCheckBox;
import com.intellij.vcs.commit.ChangesViewCommitWorkflowHandler;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** Boxes in front of the files in the commit window. Used from the interface thread. */
final class FileChecks {
    private static final Logger LOG = Logger.getInstance(FileChecks.class);

    private final Project project;
    private final Disposable parent;
    private final Runnable onChange;
    private @Nullable ChangesViewCommitWorkflowHandler followed;
    private @Nullable InclusionModel model;

    FileChecks(@NotNull Project project, @NotNull Disposable parent, @NotNull Runnable onChange) {
        this.project = project;
        this.parent = parent;
        this.onChange = onChange;
    }

    /** Null without a commit window, as with the staging area or the modal commit dialog. */
    private @Nullable InclusionModel model() {
        ChangesViewCommitWorkflowHandler handler = ChangesViewWorkflowManager.getInstance(project).getCommitWorkflowHandler();
        if (handler == followed) return model;
        followed = handler;
        model = null;
        if (handler == null) return null;
        try {
            // the interface only tells what is included, and replaces all of it at once
            Field field = handler.getClass().getDeclaredField("inclusionModel");
            field.setAccessible(true);
            InclusionModel found = (InclusionModel) field.get(handler);
            InclusionListener listener = onChange::run;
            found.addInclusionListener(listener);
            Disposer.register(parent, () -> found.removeInclusionListener(listener));
            model = found;
        } catch (ReflectiveOperationException | RuntimeException exception) {
            LOG.warn("The boxes of whole files stay apart from MxGitViewer in this version of the IDE", exception);
        }
        return model;
    }

    boolean isAvailable() {
        return model() != null;
    }

    /** State of every change and of the unversioned files that are checked. Null when there are no boxes. */
    @Nullable Map<FilePath, ThreeStateCheckBox.State> read() {
        InclusionModel model = model();
        if (model == null) return null;
        Map<FilePath, ThreeStateCheckBox.State> states = new HashMap<>();
        for (LocalChangeList list : ChangeListManager.getInstance(project).getChangeLists()) {
            for (Change change : list.getChanges()) {
                // blocks of a file can be in several lists
                states.merge(ChangesUtil.getFilePath(change), model.getInclusionState(change),
                    (one, other) -> one == other ? one : ThreeStateCheckBox.State.DONT_CARE);
            }
        }
        for (Object item : model.getInclusion()) {
            if (item instanceof FilePath path) {
                states.put(path, ThreeStateCheckBox.State.SELECTED);
            }
        }
        return states;
    }

    void check(@NotNull FilePath path, boolean isChecked) {
        InclusionModel model = model();
        if (model == null) return;
        List<Object> items = new ArrayList<>();
        ChangeListManager manager = ChangeListManager.getInstance(project);
        for (LocalChangeList list : manager.getChangeLists()) {
            for (Change change : list.getChanges()) {
                if (ChangesUtil.getFilePath(change).equals(path)) {
                    items.add(change);
                }
            }
        }
        if (items.isEmpty() && manager.getUnversionedFilesPaths().contains(path)) {
            items.add(path);
        }
        if (items.isEmpty()) return;
        if (isChecked) {
            model.addInclusion(items);
        } else {
            model.removeInclusion(items);
        }
    }

    boolean isKnown(@NotNull FilePath path) {
        ChangeListManager manager = ChangeListManager.getInstance(project);
        return manager.getChange(path) != null || manager.getUnversionedFilesPaths().contains(path);
    }
}
