const deviceList = document.getElementById('device-list');
const deviceForm = document.getElementById('add-device');
const deviceAddress = document.getElementById('device-address');
const devicePort = document.getElementById('device-port');
const deviceError = document.getElementById('device-error');

async function loadDevices() {
    try {
        const response = await fetch('/devices/list');
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const html = await response.text();
        // Leaves the list alone while nothing changes, to keep the keyboard focus
        if (deviceList.dataset.html !== html) {
            deviceList.innerHTML = html;
            deviceList.dataset.html = html;
        }
    } catch (e) {
        deviceList.dataset.html = '';
        deviceList.textContent = 'Runami is not running anymore.';
    }
}

async function changeDevices(action, body) {
    deviceError.textContent = '';
    try {
        const response = await fetch(`/devices/${action}`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(body)
        });
        if (!response.ok) {
            deviceError.textContent = (await response.json()).error;
            return false;
        }
    } catch (e) {
        deviceError.textContent = 'Runami is not running anymore.';
        return false;
    }
    await loadDevices();
    return true;
}

deviceForm.addEventListener('submit', async (e) => {
    e.preventDefault();
    const port = devicePort.value ? Number(devicePort.value) : null;
    if (await changeDevices('add', { address: deviceAddress.value, port })) {
        deviceForm.reset();
    }
});

deviceList.addEventListener('click', (e) => {
    const button = e.target.closest('[data-remove-host]');
    if (!button) return;
    changeDevices('remove', {
        host: button.dataset.removeHost,
        port: Number(button.dataset.removePort)
    });
});

// Devices come and go, so keep the list fresh while someone is looking at it
async function refreshDevices() {
    if (!document.hidden) await loadDevices();
    setTimeout(refreshDevices, 5000);
}
refreshDevices();
