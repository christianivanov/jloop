package com.example.greetings;

import org.springframework.stereotype.Component;

@Component
public class PoliteGreeter implements Greeter {
    @Override
    public String greet(String name) {
        return "Good morning, " + TextUtils.capitalize(name) + ".";
    }
}
