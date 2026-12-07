package com.example.loans;

import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.math.BigDecimal;
import java.util.Properties;

/** Default annual rates per product, read from rates.properties on the classpath. */
public final class RateTable implements RateSource {
    private final Properties rates;

    /** For ServiceLoader. */
    public RateTable() {
        this(readRates());
    }

    private RateTable(Properties rates) {
        this.rates = rates;
    }

    public static RateTable load() {
        return new RateTable();
    }

    private static Properties readRates() {
        Properties rates = new Properties();
        try (InputStream in = RateTable.class.getResourceAsStream("/rates.properties")) {
            if (in == null) {
                throw new IllegalStateException("rates.properties not found on the classpath");
            }
            rates.load(in);
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        return rates;
    }

    @Override
    public BigDecimal annualRatePercent(String product) {
        String value = rates.getProperty(product);
        if (value == null) {
            throw new IllegalArgumentException("unknown product: " + product);
        }
        return new BigDecimal(value);
    }
}
