package jloop.runner;

import java.io.IOException;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import org.junit.platform.engine.DiscoverySelector;
import org.junit.platform.engine.TestExecutionResult;
import org.junit.platform.engine.TestSource;
import org.junit.platform.engine.discovery.DiscoverySelectors;
import org.junit.platform.engine.support.descriptor.ClassSource;
import org.junit.platform.engine.support.descriptor.MethodSource;
import org.junit.platform.launcher.Launcher;
import org.junit.platform.launcher.LauncherDiscoveryRequest;
import org.junit.platform.launcher.TestExecutionListener;
import org.junit.platform.launcher.TestIdentifier;
import org.junit.platform.launcher.core.LauncherDiscoveryRequestBuilder;
import org.junit.platform.launcher.core.LauncherFactory;

/**
 * Runs the given test classes with the JUnit Platform Launcher and writes one JSON object per line
 * to the events file. jloop compiles this file during `init`, with the project's own javac and
 * junit-platform-launcher.
 *
 * <p>Arguments: the events file and a file with one test class name per line. Results never go to
 * standard output, because the tests write there too. The last line is {"event":"done"}: if it is
 * missing, the JVM died before the run finished.
 */
public final class Runner {

    private Runner() {
    }

    public static void main(String[] args) throws IOException {
        if (args.length != 2) {
            System.err.println("usage: Runner <events-file> <classes-file>");
            System.exit(3);
        }
        List<DiscoverySelector> selectors = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[1]), StandardCharsets.UTF_8)) {
            if (!line.isBlank()) {
                selectors.add(DiscoverySelectors.selectClass(line.strip()));
            }
        }
        try (Writer writer = Files.newBufferedWriter(Path.of(args[0]), StandardCharsets.UTF_8)) {
            Events events = new Events(writer);
            if (!selectors.isEmpty()) {
                LauncherDiscoveryRequest request =
                        LauncherDiscoveryRequestBuilder.request().selectors(selectors).build();
                Launcher launcher = LauncherFactory.create();
                launcher.execute(request, new Listener(events));
            }
            events.write("{\"event\":\"done\"}");
        }
        // Like Surefire: threads left running by the tests must not keep the JVM alive.
        System.exit(0);
    }

    /** Writes complete lines and flushes each one, so a crash never leaves half an event. */
    private static final class Events {
        private final Writer writer;

        Events(Writer writer) {
            this.writer = writer;
        }

        synchronized void write(String json) {
            try {
                writer.write(json);
                writer.write('\n');
                writer.flush();
            } catch (IOException e) {
                throw new java.io.UncheckedIOException(e);
            }
        }
    }

    private static final class Listener implements TestExecutionListener {
        private final Events events;

        Listener(Events events) {
            this.events = events;
        }

        @Override
        public void executionStarted(TestIdentifier id) {
            if (id.isTest()) {
                events.write("{\"event\":\"start\"," + describe(id) + "}");
            }
        }

        @Override
        public void executionSkipped(TestIdentifier id, String reason) {
            if (id.isTest() || isClass(id)) {
                events.write("{\"event\":\"finish\"," + describe(id)
                        + ",\"status\":\"SKIPPED\",\"reason\":" + str(reason) + "}");
            }
        }

        @Override
        public void executionFinished(TestIdentifier id, TestExecutionResult result) {
            boolean failed = result.getStatus() == TestExecutionResult.Status.FAILED;
            if (!id.isTest() && !failed) {
                return;
            }
            StringBuilder json = new StringBuilder("{\"event\":\"finish\",").append(describe(id));
            json.append(",\"status\":").append(str(result.getStatus().name()));
            Optional<Throwable> error = result.getThrowable();
            if (error.isPresent()) {
                json.append(",\"failure\":");
                failure(json, error.get(), true, 0);
            }
            events.write(json.append('}').toString());
        }

        private static boolean isClass(TestIdentifier id) {
            return id.getSource().filter(ClassSource.class::isInstance).isPresent();
        }

        private static String describe(TestIdentifier id) {
            StringBuilder json = new StringBuilder();
            json.append("\"id\":").append(str(id.getUniqueId()));
            json.append(",\"test\":").append(id.isTest());
            json.append(",\"display\":").append(str(id.getDisplayName()));
            TestSource source = id.getSource().orElse(null);
            if (source instanceof MethodSource) {
                MethodSource method = (MethodSource) source;
                json.append(",\"class\":").append(str(method.getClassName()));
                json.append(",\"method\":").append(str(method.getMethodName()));
            } else if (source instanceof ClassSource) {
                json.append(",\"class\":").append(str(((ClassSource) source).getClassName()));
            }
            return json.toString();
        }

        private static void failure(StringBuilder json, Throwable error, boolean withTrace, int depth) {
            json.append("{\"type\":").append(str(error.getClass().getName()));
            json.append(",\"assertion\":").append(error instanceof AssertionError);
            json.append(",\"message\":").append(str(error.getMessage()));
            json.append(",\"frames\":[");
            StackTraceElement[] frames = error.getStackTrace();
            for (int i = 0; i < frames.length; i++) {
                StackTraceElement frame = frames[i];
                if (i > 0) {
                    json.append(',');
                }
                json.append("{\"class\":").append(str(frame.getClassName()));
                json.append(",\"method\":").append(str(frame.getMethodName()));
                json.append(",\"file\":").append(str(frame.getFileName()));
                json.append(",\"line\":").append(frame.getLineNumber()).append('}');
            }
            json.append(']');
            Throwable cause = error.getCause();
            if (cause != null && cause != error && depth < 20) {
                json.append(",\"cause\":");
                failure(json, cause, false, depth + 1);
            }
            if (withTrace) {
                StringWriter trace = new StringWriter();
                error.printStackTrace(new PrintWriter(trace));
                json.append(",\"trace\":").append(str(trace.toString()));
            }
            json.append('}');
        }

        private static String str(String value) {
            if (value == null) {
                return "null";
            }
            StringBuilder out = new StringBuilder(value.length() + 2).append('"');
            for (int i = 0; i < value.length(); i++) {
                char c = value.charAt(i);
                switch (c) {
                    case '"': out.append("\\\""); break;
                    case '\\': out.append("\\\\"); break;
                    case '\n': out.append("\\n"); break;
                    case '\r': out.append("\\r"); break;
                    case '\t': out.append("\\t"); break;
                    default:
                        if (c < 0x20) {
                            out.append(String.format("\\u%04x", (int) c));
                        } else {
                            out.append(c);
                        }
                }
            }
            return out.append('"').toString();
        }
    }
}
