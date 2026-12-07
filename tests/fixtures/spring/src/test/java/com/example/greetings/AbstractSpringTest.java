package com.example.greetings;

import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.context.ApplicationContext;
import org.springframework.test.context.junit.jupiter.SpringJUnitConfig;

/** Base class for tests that need the whole context. */
@SpringJUnitConfig(AppConfig.class)
abstract class AbstractSpringTest {

    @Autowired
    protected ApplicationContext context;
}
