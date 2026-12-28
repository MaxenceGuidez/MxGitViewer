package com.mxgitviewer.link;

import com.intellij.diff.util.Side;
import com.intellij.openapi.editor.Document;
import com.intellij.openapi.util.TextRange;
import com.intellij.openapi.vcs.ex.LocalRange;
import com.intellij.openapi.vcs.ex.PartialLocalLineStatusTracker;
import com.intellij.openapi.vcs.ex.Range;
import com.intellij.openapi.vcs.ex.RangeExclusionState;
import kotlin.Unit;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

import java.util.BitSet;
import java.util.List;

/** Reads and changes which lines of a file go into the next commit. */
final class LinePicks {
    private LinePicks() {
    }

    /**
     * Null while the tracker does not know its changes yet. Blocks out of the active list are not in the next commit,
     * unless there is none because the commit window tells it.
     */
    static @Nullable Protocol.Lines read(@NotNull PartialLocalLineStatusTracker tracker, @Nullable String activeList) {
        List<? extends Range> ranges = tracker.getRanges();
        if (ranges == null || ranges.isEmpty()) return null;
        BitSet removed = new BitSet();
        BitSet added = new BitSet();
        boolean hasIncluded = false;
        for (Range range : ranges) {
            if (!(range instanceof LocalRange local)) return null;
            RangeExclusionState state = local.getExclusionState();
            boolean isActive = activeList == null || local.getChangelistId().equals(activeList);
            hasIncluded |= isActive && state.getHasIncluded();
            if (!isActive || !state.getHasIncluded()) {
                removed.set(range.getVcsLine1(), range.getVcsLine2());
                added.set(range.getLine1(), range.getLine2());
            } else if (state instanceof RangeExclusionState.Partial partial) {
                partial.iterateDeletionOffsets((start, end, isIncluded) -> {
                    removed.set(range.getVcsLine1() + start, range.getVcsLine1() + end, !isIncluded);
                    return Unit.INSTANCE;
                });
                partial.iterateAdditionOffsets((start, end, isIncluded) -> {
                    added.set(range.getLine1() + start, range.getLine1() + end, !isIncluded);
                    return Unit.INSTANCE;
                });
            }
        }
        if (removed.isEmpty() && added.isEmpty()) return Protocol.Lines.Whole.ALL;
        if (!hasIncluded) return Protocol.Lines.Whole.NONE;
        String text = Protocol.fingerprint(tracker.getDocument().getImmutableCharSequence());
        return new Protocol.Lines.Except(text, removed, added);
    }

    /** Does nothing when the numbers are about another version of the file. */
    static void write(@NotNull PartialLocalLineStatusTracker tracker, @NotNull Protocol.Lines lines) {
        if (!(lines instanceof Protocol.Lines.Except except)) {
            tracker.setExcludedFromCommit(lines == Protocol.Lines.Whole.NONE);
            return;
        }
        List<? extends Range> ranges = tracker.getRanges();
        if (ranges == null) return;
        if (!Protocol.fingerprint(tracker.getDocument().getImmutableCharSequence()).equals(except.text())) return;
        // leaving out lines of one side of a whole block would leave out its other side too, adding lines does not
        tracker.setExcludedFromCommit(true);
        include(tracker, tracker.getVcsDocument(), ranges, except.removed(), Side.LEFT);
        include(tracker, tracker.getDocument(), ranges, except.added(), Side.RIGHT);
    }

    private static void include(
        PartialLocalLineStatusTracker tracker, Document document, List<? extends Range> ranges, BitSet leftOut, Side side
    ) {
        BitSet changed = new BitSet();
        for (Range range : ranges) {
            boolean isLeft = side == Side.LEFT;
            changed.set(isLeft ? range.getVcsLine1() : range.getLine1(), isLeft ? range.getVcsLine2() : range.getLine2());
        }
        BitSet excluded = (BitSet) leftOut.clone();
        excluded.and(changed);
        // git does not always blame the same one of several identical lines
        leftOut.stream()
            .filter(line -> !changed.get(line) && line < document.getLineCount())
            .forEach(line -> {
                int closest = closestIdentical(document, changed, excluded, line);
                if (closest >= 0) {
                    excluded.set(closest);
                }
            });
        BitSet included = (BitSet) changed.clone();
        included.andNot(excluded);
        if (!included.isEmpty()) {
            tracker.setPartiallyExcludedFromCommit(included, side, false);
        }
    }

    private static int closestIdentical(Document document, BitSet changed, BitSet taken, int line) {
        String text = lineText(document, line);
        return changed.stream()
            .filter(other -> !taken.get(other) && other < document.getLineCount())
            .filter(other -> lineText(document, other).equals(text))
            .boxed()
            .min((left, right) -> Integer.compare(Math.abs(left - line), Math.abs(right - line)))
            .orElse(-1);
    }

    private static String lineText(Document document, int line) {
        return document.getText(new TextRange(document.getLineStartOffset(line), document.getLineEndOffset(line)));
    }
}
