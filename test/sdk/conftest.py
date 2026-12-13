def pytest_configure(config):
    config.addinivalue_line("markers", "smoke: fast checks the release train runs")
