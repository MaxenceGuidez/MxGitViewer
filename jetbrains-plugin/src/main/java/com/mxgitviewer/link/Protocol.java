package com.mxgitviewer.link;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonPrimitive;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.BitSet;
import java.util.List;

/** Messages shared with MxGitViewer, see src/changelists/live.rs there. */
final class Protocol {
    static final int VERSION = 1;

    private Protocol() {
    }

    /** Paths are relative to the repository. */
    record Change(@Nullable String before, @Nullable String after) {
        static Change read(JsonObject json) {
            return new Change(text(json, "before"), text(json, "after"));
        }

        JsonObject write() {
            JsonObject json = new JsonObject();
            json.addProperty("before", before);
            json.addProperty("after", after);
            return json;
        }
    }

    sealed interface Edit {
        record Create(String id, String name) implements Edit {
        }

        record Rename(String id, String name) implements Edit {
        }

        record Delete(String id) implements Edit {
        }

        record Activate(String id) implements Edit {
        }

        record Move(Change change, String list) implements Edit {
        }

        /** Null for an edit that this version does not know. */
        static @Nullable Edit read(JsonObject json) {
            String kind = json.keySet().iterator().next();
            JsonObject fields = json.getAsJsonObject(kind);
            return switch (kind) {
                case "Create" -> new Create(text(fields, "id"), text(fields, "name"));
                case "Rename" -> new Rename(text(fields, "id"), text(fields, "name"));
                case "Delete" -> new Delete(text(fields, "id"));
                case "Activate" -> new Activate(text(fields, "id"));
                case "Move" -> new Move(Change.read(fields.getAsJsonObject("change")), text(fields, "list"));
                default -> null;
            };
        }
    }

    /** Lines of a file that go into the next commit. */
    sealed interface Lines {
        enum Whole implements Lines {
            ALL, NONE
        }

        /** Every line except these ones, numbered from 0 here and from 1 in the messages. */
        record Except(String text, BitSet removed, BitSet added) implements Lines {
        }

        static Lines read(JsonElement json) {
            if (json.isJsonPrimitive()) return json.getAsString().equals("All") ? Whole.ALL : Whole.NONE;
            JsonObject fields = json.getAsJsonObject().getAsJsonObject("Except");
            return new Except(text(fields, "text"), numbers(fields, "removed"), numbers(fields, "added"));
        }

        default JsonElement write() {
            return switch (this) {
                case Whole whole -> new JsonPrimitive(whole == Whole.ALL ? "All" : "None");
                case Except except -> {
                    JsonObject fields = new JsonObject();
                    fields.addProperty("text", except.text);
                    fields.add("removed", array(except.removed));
                    fields.add("added", array(except.added));
                    JsonObject json = new JsonObject();
                    json.add("Except", fields);
                    yield json;
                }
            };
        }

        private static BitSet numbers(JsonObject json, String name) {
            BitSet lines = new BitSet();
            for (JsonElement number : json.getAsJsonArray(name)) {
                lines.set(number.getAsInt() - 1);
            }
            return lines;
        }

        private static JsonArray array(BitSet lines) {
            JsonArray array = new JsonArray();
            lines.stream().forEach(line -> array.add(line + 1));
            return array;
        }
    }

    record FileLines(String path, Lines lines) {
        JsonObject write() {
            JsonObject json = new JsonObject();
            json.addProperty("path", path);
            json.add("lines", lines.write());
            return json;
        }
    }

    record Request(List<Edit> edits, List<FileLines> lines) {
        static Request read(JsonObject json) {
            List<Edit> edits = new ArrayList<>();
            for (JsonElement element : json.getAsJsonArray("edits")) {
                Edit edit = Edit.read(element.getAsJsonObject());
                if (edit != null) {
                    edits.add(edit);
                }
            }
            List<FileLines> lines = new ArrayList<>();
            for (JsonElement element : json.getAsJsonArray("lines")) {
                JsonObject file = element.getAsJsonObject();
                lines.add(new FileLines(text(file, "path"), Lines.read(file.get("lines"))));
            }
            return new Request(edits, lines);
        }
    }

    /** Fingerprint of a text whose lines end with \n (64-bit FNV-1a). */
    static @NotNull String fingerprint(@NotNull CharSequence text) {
        long hash = 0xcbf29ce484222325L;
        for (byte value : text.toString().getBytes(StandardCharsets.UTF_8)) {
            hash = (hash ^ (value & 0xff)) * 0x100000001b3L;
        }
        return String.format("%016x", hash);
    }

    private static @Nullable String text(JsonObject json, String name) {
        JsonElement value = json.get(name);
        return value == null || value.isJsonNull() ? null : value.getAsString();
    }
}
