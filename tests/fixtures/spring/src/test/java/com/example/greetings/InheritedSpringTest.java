package com.example.greetings;

import static org.junit.jupiter.api.Assertions.assertTrue;

import org.junit.jupiter.api.Test;

/** Uses the Spring context through its superclass. */
class InheritedSpringTest extends AbstractSpringTest {

    @Test
    void theAuditLogIsABean() {
        assertTrue(context.containsBean("auditLog"));
    }
}
