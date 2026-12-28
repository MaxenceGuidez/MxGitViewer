package com.mxgitviewer.link;

import com.intellij.openapi.project.Project;
import com.intellij.openapi.vcs.FilePath;
import com.intellij.openapi.vcs.changes.Change;
import com.intellij.openapi.vcs.changes.ChangeListManager;
import com.intellij.openapi.vcs.changes.LocalChangeList;
import com.intellij.vcsUtil.VcsUtil;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

import java.nio.file.Path;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** Applies to the changelists of the IDE the edits made in MxGitViewer. */
final class ListEdits {
    private final ChangeListManager manager;
    private final Path root;
    /** The IDE names its lists itself: identifiers given by MxGitViewer, and the ones they became. */
    private final Map<String, String> created = new HashMap<>();

    ListEdits(@NotNull Project project, @NotNull Path root) {
        this.manager = ChangeListManager.getInstance(project);
        this.root = root;
    }

    void apply(@NotNull Protocol.Edit edit) {
        switch (edit) {
            case Protocol.Edit.Create create -> {
                LocalChangeList known = manager.findChangeList(create.name());
                LocalChangeList list = known != null ? known : manager.addChangeList(create.name(), null);
                created.put(create.id(), list.getId());
            }
            case Protocol.Edit.Rename rename -> {
                LocalChangeList list = find(rename.id());
                if (list != null && manager.findChangeList(rename.name()) == null) {
                    manager.editName(list.getName(), rename.name());
                }
            }
            case Protocol.Edit.Delete delete -> remove(find(delete.id()));
            case Protocol.Edit.Activate activate -> {
                LocalChangeList list = find(activate.id());
                if (list != null) {
                    manager.setDefaultChangeList(list);
                }
            }
            case Protocol.Edit.Move move -> {
                LocalChangeList list = find(move.list());
                Change change = find(move.change());
                if (list != null && change != null) {
                    manager.moveChangesTo(list, change);
                }
            }
        }
    }

    @Nullable Change find(@NotNull Protocol.Change change) {
        Change found = change.after() == null ? null : manager.getChange(pathOf(change.after()));
        return found != null || change.before() == null ? found : manager.getChange(pathOf(change.before()));
    }

    @NotNull FilePath pathOf(@NotNull String path) {
        return VcsUtil.getFilePath(root.resolve(path), false);
    }

    private @Nullable LocalChangeList find(String id) {
        return manager.getChangeList(created.getOrDefault(id, id));
    }

    /** Its changes go to the active list. */
    private void remove(@Nullable LocalChangeList list) {
        List<LocalChangeList> lists = manager.getChangeLists();
        if (list == null || lists.size() < 2) return;
        if (list.isDefault()) {
            lists.stream().filter(other -> !other.getId().equals(list.getId())).findFirst()
                .ifPresent(manager::setDefaultChangeList);
        }
        manager.removeChangeList(list.getName());
    }
}
