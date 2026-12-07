package com.example.greetings;

import static org.junit.jupiter.api.Assertions.assertTrue;

import org.junit.jupiter.api.Test;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.context.ApplicationContext;

/** Uses the Spring context through a project annotation. */
@SpringContextTest
class AnnotatedSpringTest {

    @Autowired
    ApplicationContext context;

    @Test
    void theGreeterIsABean() {
        assertTrue(context.containsBean("politeGreeter"));
    }
}
