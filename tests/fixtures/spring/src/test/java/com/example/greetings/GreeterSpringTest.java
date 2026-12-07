package com.example.greetings;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.test.context.junit.jupiter.SpringJUnitConfig;

/** Uses the Spring context directly. */
@SpringJUnitConfig(AppConfig.class)
class GreeterSpringTest {

    @Autowired
    Greeter greeter;

    @Test
    void greetsPolitely() {
        assertEquals("Good morning, Ada.", greeter.greet("ada"));
    }
}
