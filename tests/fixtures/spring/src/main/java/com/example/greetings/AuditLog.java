package com.example.greetings;

import java.util.ArrayList;
import java.util.List;
import org.springframework.stereotype.Component;

/** A bean nothing names: Spring finds it by scanning the package. */
@Component
public class AuditLog {
    private final List<String> entries = new ArrayList<>();

    public void record(String entry) {
        entries.add(entry);
    }

    public int size() {
        return entries.size();
    }
}
