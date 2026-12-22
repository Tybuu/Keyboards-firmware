use core::{cell::RefCell, ptr::null_mut};
use std::{collections::vec_deque::VecDeque, rc::Rc};

use crate::radio::{
    BUFFER_SIZE, Packet, PacketChannel, RadioDriver, RadioInterruptState, RadioTrigger, TimerDriver,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestRadioState {
    Disabled,
    Tx,
    Rx,
}

#[derive(Debug)]
pub struct TestRadioDriver {
    pub cur_packet: *mut u8,
    pub state: TestRadioState,
    pub rx_match: u8,
}

impl TestRadioDriver {
    pub const fn new() -> Self {
        Self {
            cur_packet: null_mut(),
            state: TestRadioState::Disabled,
            rx_match: 0,
        }
    }

    pub fn get_packet(&self) -> Packet {
        let mut packet = Packet::default();
        unsafe {
            for i in 0..BUFFER_SIZE {
                packet.buffer[i] = *self.cur_packet.offset(i.cast_signed());
            }
        }
        packet
    }

    pub fn write_packet(&mut self, packet: Packet) {
        unsafe {
            for i in 0..BUFFER_SIZE {
                *self.cur_packet.offset(i.cast_signed()) = packet.buffer[i];
            }
        }
    }
}

impl RadioDriver for TestRadioDriver {
    const DEFAULT: Self = Self::new();
    fn is_disabled(&self) -> bool {
        self.state == TestRadioState::Disabled
    }

    fn disable(&mut self) {
        self.state = TestRadioState::Disabled;
    }

    fn set_packet(&mut self, packet: &mut crate::radio::Packet) {
        self.cur_packet = packet.buffer.as_mut_ptr()
    }

    fn crc_ok(&self) -> bool {
        true
    }

    fn start_tx(&mut self) {
        assert!(!self.cur_packet.is_null());
        self.state = TestRadioState::Tx;
    }

    fn start_rx(&mut self) {
        assert!(!self.cur_packet.is_null());
        self.state = TestRadioState::Rx;
    }

    fn rx_match(&self) -> u8 {
        self.rx_match
    }
}

#[derive(Debug)]
pub struct TestTimerDriver {
    pub global_time: Option<Rc<RefCell<u32>>>,
    start_time: Option<u32>,
    duration: u32,
}

impl TestTimerDriver {
    pub const fn new() -> Self {
        Self {
            global_time: None,
            start_time: None,
            duration: 0,
        }
    }
}

impl TimerDriver for TestTimerDriver {
    const DEFAULT: Self = Self::new();
    fn start_timer(&mut self) {
        assert!(self.global_time.is_some());
        self.start_time = self.global_time.as_ref().map(|x| *x.borrow());
    }

    fn stop_timer(&mut self) {
        self.start_time = None
    }

    fn clear_timer(&mut self) {
        self.start_time = None;
        self.duration = 0;
    }

    fn set_timer_duration(&mut self, time_us: u32) {
        self.duration = time_us;
    }

    fn timer_finished(&self) -> bool {
        let global_time = *self
            .global_time
            .as_ref()
            .expect("Global time not initialized!")
            .borrow();
        if let Some(start_time) = self.start_time {
            global_time >= start_time + self.duration
        } else {
            false
        }
    }
}

#[derive(Debug)]
pub struct TestChannel {
    pub packet_channel: RefCell<VecDeque<Packet>>,
    pub tx_done: RefCell<VecDeque<()>>,
}

impl TestChannel {
    pub const fn new() -> Self {
        Self {
            packet_channel: RefCell::new(VecDeque::new()),
            tx_done: RefCell::new(VecDeque::new()),
        }
    }
}

impl PacketChannel for TestChannel {
    const DEFAULT: Self = Self::new();

    fn send_packet(&self, packet: &Packet) {
        self.packet_channel.borrow_mut().push_back(*packet);
    }

    fn packet_tx_finished(&self) {
        self.tx_done.borrow_mut().push_back(());
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct TestMessage {
    packet: Packet,
    timestamp: u32,
    duration: u32,
    tx_id: usize,
    rx_id: usize,
}

impl TestMessage {
    pub fn deadline(&self) -> u32 {
        self.timestamp + self.duration
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct MessageEvent {
    packet: Packet,
    tx_id: usize,
    rx_id: usize,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum RadioEventData {
    MessageInAir(MessageEvent),
    PacketRx(MessageEvent),
    TxDone(usize),
    TimerInterrupt(usize),
    None,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct RadioEvent {
    timestamp: u32,
    event: RadioEventData,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum RadioTickOutput {
    TxPacket(Packet),
    TimerFired,
    RxPacket(Packet),
    TxFinished,
    None,
}

#[derive(Debug, Default)]
pub struct TestRadio {
    radio: RadioInterruptState<TestRadioDriver, TestTimerDriver, TestChannel>,
    rx_queue: VecDeque<(Packet, u8)>,
}
impl TestRadio {
    pub const fn new() -> Self {
        Self {
            radio: RadioInterruptState::new(),
            rx_queue: VecDeque::new(),
        }
    }

    pub fn handle_tick(&mut self) -> RadioTickOutput {
        match self.radio.radio.state {
            TestRadioState::Disabled => RadioTickOutput::None,
            TestRadioState::Tx => {
                let packet = self.radio.radio.get_packet();
                self.radio.radio.disable();
                self.radio.step(RadioTrigger::Radio);
                RadioTickOutput::TxPacket(packet)
            }
            TestRadioState::Rx => {
                if let Some((packet, rx_match)) = self.rx_queue.pop_front() {
                    self.radio.radio.rx_match = rx_match;
                    self.radio.radio.write_packet(packet);
                    self.radio.radio.disable();
                    self.radio.step(RadioTrigger::Radio);
                    RadioTickOutput::None
                } else if self.radio.timer.timer_finished() {
                    self.rx_queue.clear();
                    self.radio.step(RadioTrigger::Timer);
                    RadioTickOutput::TimerFired
                } else {
                    RadioTickOutput::None
                }
            }
        }
    }

    pub fn handle_channels(&mut self) -> RadioTickOutput {
        if let Some(packet) = self.radio.chan.packet_channel.borrow_mut().pop_front() {
            RadioTickOutput::RxPacket(packet)
        } else if self.radio.chan.tx_done.borrow_mut().pop_front().is_some() {
            RadioTickOutput::TxFinished
        } else {
            RadioTickOutput::None
        }
    }
}
